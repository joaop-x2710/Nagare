use std::{
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail};
use chrono::Local;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, ObjectFit, Pixels, SharedString, Subscription, Task,
    UniformListScrollHandle, WeakEntity, Window, div, img, prelude::*, rems, white,
};
use gpui_component::{
    button::Button,
    slider::{SliderEvent, SliderState},
};

use crate::{
    anilist::{self, ListEntry},
    app::{Nagare, Shared},
    cache, date,
    db::{self, Db},
    meta::{Anime, EpKey},
    nyaa::Candidate,
    player::{
        host::Host,
        mpv::{self, Mpv, MpvEvent, Osd, State},
        subs::{Look, Size},
        quality::{self, Mode},
        thumbs::Thumbs,
    },
    session::ask_seen,
    torrent::{Engine, NeedFile, Stats},
    ui::{
        self, art,
        episodes::EpisodesView,
        player_bar::{self, Bar, Wait},
        player_menu::{self, Jump, Menu, Online},
        player_panel::Panel,
        shape, shell,
        theme::{self, Paleta},
    },
};

const ROUNDED: &str = "Rounded Mplus 1c";
const PT_LANGS: &[&str] = &["por", "pt", "pt-br", "ptb", "pob"];
/// Sem byte novo por esse tempo (0 seeders ou peers que conectam e não mandam nada): só avisa.
/// Um enxame de teste com 2 a 3 seeders leva até ~14 s pro 1º byte.
const WARN_AFTER: Duration = Duration::from_secs(20);
/// Nenhum byte por 1 min = enxame morto, não lento: aí sim o mpv para (se estiver esperando dado).
/// Vale pro 1º byte e pro meio: num seek em enxame lento alguma peça chega nesse tempo.
/// É o mesmo prazo do `network-timeout` do mpv.
const STOP_AFTER: Duration = Duration::from_secs(60);
/// O mpv caiu de novo dentro desse tempo: o problema é o arquivo ou a placa, reabrir não resolve.
const FELL_AGAIN: Duration = Duration::from_secs(60);

/// Só quem quer português (ou nunca escolheu) é avisado de que falta.
fn wants_portuguese(chosen: Option<&str>) -> bool {
    chosen.is_none_or(|l| PT_LANGS.contains(&l.to_lowercase().as_str()))
}

/// O `file_error` do mpv vem em inglês.
fn load_error(error: &str) -> &'static str {
    match error {
        "unrecognized file format" | "no audio or video data played" => "O arquivo está com defeito ou não é um vídeo.",
        _ => "O arquivo não abriu.",
    }
}

/// O que fazer com um release que deu lugar a outro.
#[derive(Debug, PartialEq)]
enum Leftover {
    Keep,
    Stop,
    Drop,
}

/// `new` = o que fica. Trocar de episódio nunca apaga do disco; no mesmo pacote nada é solto.
fn leftover(hash: &str, episode: u32, new_hash: Option<&str>, new_episode: Option<u32>) -> Leftover {
    if new_hash == Some(hash) {
        Leftover::Keep
    } else if new_episode.is_some_and(|e| e != episode) {
        Leftover::Stop
    } else {
        Leftover::Drop
    }
}

/// Incompleto e sem progresso há mais de `limit`.
fn stalled(st: &Stats, since_progress: Duration, limit: Duration) -> bool {
    !(st.total > 0 && st.downloaded >= st.total) && since_progress > limit
}

/// Por que o vídeo não está tocando.
#[derive(Clone, PartialEq)]
pub(super) enum Trouble {
    NoSeeders,
    Open(SharedString),
    Fell,
}

/// O que está na tela: redesenha só quando isto muda (barra escondida e nada acontecendo = nada).
#[derive(PartialEq)]
struct Seen {
    bar: bool,
    drawn: bool,
    state: Option<State>,
    wait: Option<Wait>,
    flash: bool,
    complete: bool,
    jump: Option<Jump>,
    card: bool,
    downloaded: Option<String>,
    thumbs: Option<u64>,
}

pub struct PlayerView {
    pub(super) shared: Shared,
    root: WeakEntity<Nagare>,
    pub(super) host: Rc<Host>,
    pub(super) episodes: Option<Entity<EpisodesView>>,
    pub(super) anime: Anime,
    pub(super) episode: u32,
    target: Option<EpKey>,
    pub(super) releases: Vec<Candidate>,
    other_seasons: Vec<Candidate>,
    auto: bool,
    pub(super) current: usize,
    /// info_hash do que o mpv está tocando.
    playing: Option<String>,
    /// Nome do arquivo tocando, pra lista de releases.
    file: Option<String>,
    pub(super) stats: Option<Stats>,
    pub(super) complete: bool,
    /// O mpv do release aberto; teclado e botões falam com ele sem esperar.
    pub(super) mpv: Option<Arc<Mpv>>,
    pub(super) state: State,
    /// Último (time-pos, duration) lido do mpv.
    pos: Option<(f64, f64)>,
    /// Quando o `downloaded` mudou pela última vez (ou o release abriu), e o valor visto.
    progress_at: Instant,
    last_downloaded: u64,
    pub(super) trouble: Option<Trouble>,
    /// Arquivo escolhido na mão dentro de um batch (zera ao trocar de release).
    chosen: Option<usize>,
    /// Vídeos do batch quando nenhum arquivo bateu com o episódio: o usuário escolhe um.
    pub(super) choices: Option<Vec<(usize, String, u64)>>,
    fell_at: Option<Instant>,
    pub(super) ended: bool,
    pub(super) panel: Option<Panel>,
    /// Conta as aberturas, para a entrada animar de novo.
    pub(super) panel_opens: usize,
    /// A linha do painel que recebe o foco.
    pub(super) panel_row: usize,
    pub(super) panel_focus: FocusHandle,
    pub(super) panel_scroll: UniformListScrollHandle,
    /// Fechar o painel volta a tocar só se foi ele que pausou.
    pub(super) paused_by_panel: bool,
    /// O episódio que está sendo procurado no Nyaa.
    pub(super) searching: Option<u32>,
    /// Onde o vídeo estava ao trocar de release.
    resume: Option<f64>,
    /// O endereço que o mpv abriu, para as miniaturas. Nunca vai pra tela nem log.
    source: Option<String>,
    thumbs: Option<Thumbs>,
    pub(super) menu: Option<Menu>,
    /// O menu que o clique em curso fechou por fora.
    pub(super) dismissed: Option<Menu>,
    /// A opção (e qual) que recebe o foco quando o menu abre pelo teclado.
    pub(super) menu_focus: FocusHandle,
    pub(super) menu_start: usize,
    pub(super) menu_box: FocusHandle,
    pub(super) menu_return: Option<FocusHandle>,
    pub(super) mode: Mode,
    pub(super) look: Look,
    pub(super) size: Size,
    /// O que já foi para o mpv deste arquivo; `None` = nada ainda.
    pub(super) shaders: Option<Vec<&'static str>>,
    pub(super) sub_pos: Option<i64>,
    /// A última área do vídeo vista e desde quando.
    pub(super) osd_seen: Option<(Osd, Instant)>,
    pub(super) online: Online,
    pub(super) card_closed: bool,
    // Abrir + laço de 100 ms; trocar ou soltar cancela.
    task: Option<Task<()>>,
    slot: Arc<Slot>,
    pub(super) bar: Bar,
    pub(super) volume: u8,
    /// Mudou e ainda não foi para o banco.
    volume_changed: Option<Instant>,
    pub(super) volume_slider: Entity<SliderState>,
    pub(super) focus: FocusHandle,
    /// A tecla em curso é repetição.
    held: bool,
    /// `rem` do último desenho, para as contas em pixel.
    pub(super) rem: Pixels,
    seen: Option<Seen>,
    _volume: Subscription,
    _episodes: Option<Subscription>,
}

/// O que o mpv tem carregado. O `open()` roda no background e não é cancelado quando a tarefa da UI cai:
/// cada abrir ou Voltar sobe a geração, e o `open()` só carrega no mpv se ainda for o pedido atual.
/// Conferir a geração, carregar e anotar o hash acontecem sob o mesmo lock que o Voltar usa pro `stop`.
#[derive(Default)]
struct Slot {
    generation: AtomicU64,
    /// Hash e episódio.
    loaded: Mutex<Option<(String, u32)>>,
    /// .torrent e episódio do pedido atual (`None` depois do Voltar): um open() substituído não larga o mesmo release.
    want: Mutex<Option<(String, u32)>>,
}

impl Slot {
    /// Novo pedido (abrir ou Voltar): o que estiver em curso deixa de ser o atual.
    fn bump(&self) -> u64 {
        self.request(None)
    }

    /// Como `bump`, anotando o .torrent pedido.
    fn request(&self, pick: Option<(&str, u32)>) -> u64 {
        let mut want = self.want.lock().unwrap();
        *want = pick.map(|(url, episode)| (url.to_owned(), episode));
        self.generation.fetch_add(1, SeqCst) + 1
    }

    /// Roda `load` e anota `hash` só se `generation` ainda é o pedido atual.
    /// `None` = substituído, nada rodou. `Some(antes)` = carregou, e `antes` é o que estava carregado.
    fn load_if_current(
        &self,
        generation: u64,
        hash: &str,
        episode: u32,
        load: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<Option<Option<(String, u32)>>> {
        let mut loaded = self.loaded.lock().unwrap();
        if self.generation.load(SeqCst) != generation {
            return Ok(None);
        }
        load()?;
        Ok(Some(loaded.replace((hash.to_owned(), episode))))
    }

    /// `hash` (aberto pelo .torrent `url`) que não vai tocar pode ir embora? Não se o mpv o tem carregado
    /// ou se o pedido atual é o mesmo release.
    fn can_drop(&self, hash: &str, url: &str) -> bool {
        self.want.lock().unwrap().as_ref().is_none_or(|w| w.0 != url) && self.loaded.lock().unwrap().as_ref().is_none_or(|l| l.0 != hash)
    }

    fn wanted_episode(&self) -> Option<u32> {
        self.want.lock().unwrap().as_ref().map(|w| w.1)
    }

    /// Para o mpv (`stop`) sem deixar um `load_if_current` passar no meio, e devolve o hash que estava carregado.
    fn unload(&self, stop: impl FnOnce()) -> Option<String> {
        let mut loaded = self.loaded.lock().unwrap();
        stop();
        loaded.take().map(|(hash, _)| hash)
    }
}

/// Larga um release que o mpv não toca mais. Se o usuário não chegou a assisti-lo, sai do disco e do cache
/// (o progresso fica); o que ele já assistiu continua no cache de fundo.
fn drop_release(db: &Db, engine: &Engine, hash: &str) {
    engine.stop_streaming(hash);
    if !db.any_watched(hash) && engine.remove(hash, true).is_ok() {
        let _ = db.forget(hash);
    }
}

fn let_go(db: &Db, engine: &Engine, hash: &str, what: Leftover) {
    match what {
        Leftover::Keep => {}
        Leftover::Stop => engine.stop_streaming(hash),
        Leftover::Drop => drop_release(db, engine, hash),
    }
}

struct Opened {
    hash: String,
    file: String,
    url: String,
    mpv: Arc<Mpv>,
    /// O número do `loadfile`, para o erro de um arquivo anterior não valer para este.
    entry: i64,
    events: Receiver<MpvEvent>,
    complete: bool,
}

/// Bloqueia (torrent, banco, IPC do mpv): rodar no background executor. A URL do stream não sai daqui.
fn open(
    shared: &Shared,
    torrent_url: &str,
    title: &str,
    watching: u32,
    episode: Option<u32>,
    target: Option<EpKey>,
    ids: &[(String, u32)],
    file: Option<usize>,
    volume: u8,
    at: Option<f64>,
    slot: &Slot,
    generation: u64,
) -> anyhow::Result<Opened> {
    let prepare = |mpv: &Mpv| {
        let (audio, sub) = (shared.db.setting("audio"), shared.db.setting("legenda"));
        let look = Look::from_key(shared.db.setting("legenda_estilo").as_deref());
        let size = Size::from_key(shared.db.setting("legenda_tamanho").as_deref());
        player_menu::prepare(mpv, volume, audio.as_deref(), sub.as_deref(), look, size)
    };
    if shared.demo {
        // a demonstração não passa pelo `start_backend`
        quality::install(&shared.dir.join("shaders"))?;
        let mpv = shared.player.open()?;
        prepare(&mpv)?;
        let events = mpv.events();
        let start = at.or_else(|| shared.db.progress("demo", watching).map(|(pos, _)| pos));
        let mut entry = 0;
        let loaded = slot.load_if_current(generation, "demo", watching, || {
            entry = mpv.load(torrent_url, title, start)?;
            mpv.command(&["set", "pause", "no"])?;
            Ok(())
        })?;
        if loaded.is_none() {
            bail!("pedido substituído");
        }
        let file = std::path::Path::new(torrent_url).file_name().unwrap_or_default().to_string_lossy().into_owned();
        return Ok(Opened { hash: "demo".into(), file, url: torrent_url.into(), mpv, entry, events, complete: true });
    }
    let engine = shared.engine.get().context("O torrent ainda está iniciando. Tenta de novo em instantes.")?;
    let mpv = shared.player.open()?;
    let s = engine.play(torrent_url, episode, target, ids, file)?;
    let start = at.or_else(|| {
        shared.db.progress(&s.info_hash, watching).filter(|_| !shared.db.is_watched(&s.info_hash, watching)).map(|(pos, _)| pos)
    });
    let complete = engine.stats(&s.info_hash).is_some_and(|st| st.total > 0 && st.downloaded >= st.total);
    // antes de tocar: trocando rápido de episódio este pode nem tocar e ainda assim fica no disco
    // shortcut: erro aqui só tira o torrent da conta do teto do cache; avisar se aparecer
    let _ = shared.db.record_size(&s.info_hash, s.total_bytes);
    let events = mpv.events();
    let mut entry = 0;
    let loaded = slot.load_if_current(generation, &s.info_hash, watching, || {
        prepare(&mpv)?;
        entry = mpv.load(&s.url, title, start)?;
        // depois do load: solto antes, o arquivo anterior voltava a tocar por um instante
        mpv.command(&["set", "pause", "no"])?;
        Ok(())
    });
    let Ok(Some(before)) = loaded else {
        // Voltar ou outro release veio antes (ou o mpv recusou): este não toca.
        if slot.can_drop(&s.info_hash, torrent_url) {
            let_go(&shared.db, engine, &s.info_hash, leftover(&s.info_hash, watching, None, slot.wanted_episode()));
        }
        loaded?;
        bail!("pedido substituído");
    };
    // o que tocava antes saiu do mpv
    if let Some((hash, episode)) = before {
        let_go(&shared.db, engine, &hash, leftover(&hash, episode, Some(&s.info_hash), Some(watching)));
    }
    cache::sweep(&shared.db, engine, cache::cap_bytes(shared.db.cache_cap_gb()));
    Ok(Opened { hash: s.info_hash, file: s.file_name, url: s.url, mpv, entry, events, complete })
}

impl PlayerView {
    pub fn new(
        shared: Shared,
        root: WeakEntity<Nagare>,
        host: Rc<Host>,
        episodes: Option<Entity<EpisodesView>>,
        anime: Anime,
        episode: u32,
        target: Option<EpKey>,
        releases: Vec<Candidate>,
        other_seasons: Vec<Candidate>,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let volume = shared.db.setting("volume").and_then(|v| v.parse::<u8>().ok()).map_or(100, |v| v.min(100));
        let volume_slider = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(f32::from(volume)));
        let _volume = cx.subscribe(&volume_slider, |this, _, e: &SliderEvent, cx| {
            if let SliderEvent::Change(v) = e {
                this.volume_picked(v.end().round() as u8, cx);
            }
        });
        let setting = |key| shared.db.setting(key);
        let mode = Mode::from_key(setting("qualidade").as_deref());
        let look = Look::from_key(setting("legenda_estilo").as_deref());
        let size = Size::from_key(setting("legenda_tamanho").as_deref());
        let _episodes = episodes.as_ref().map(|e| {
            cx.observe_in(e, window, |this, episodes, window, cx| {
                let e = episodes.read(cx);
                let (busy, asks) = (e.busy(), e.asks_release());
                if asks {
                    // nenhum grupo liberado: o diálogo é da página. Só uma vez, porque sair avisa a página de novo
                    this._episodes = None;
                    return cx.defer_in(window, |this, window, cx| this.back(window, cx));
                }
                // a página avisa a cada 5 s ao salvar o progresso: redesenha só se muda algo na tela
                if this.searching != busy || this.panel == Some(Panel::Episodes) {
                    this.searching = busy;
                    cx.notify();
                }
            })
        });
        PlayerView {
            shared,
            root,
            host,
            episodes,
            anime,
            episode,
            target,
            releases,
            other_seasons,
            auto,
            current: 0,
            playing: None,
            file: None,
            stats: None,
            complete: false,
            mpv: None,
            state: State::default(),
            pos: None,
            progress_at: Instant::now(),
            last_downloaded: 0,
            trouble: None,
            chosen: None,
            choices: None,
            fell_at: None,
            ended: false,
            panel: None,
            panel_opens: 0,
            panel_row: 0,
            panel_focus: cx.focus_handle().tab_stop(true),
            panel_scroll: UniformListScrollHandle::new(),
            paused_by_panel: false,
            searching: None,
            resume: None,
            source: None,
            thumbs: None,
            menu: None,
            dismissed: None,
            menu_focus: cx.focus_handle().tab_stop(true),
            menu_start: 0,
            menu_box: cx.focus_handle(),
            menu_return: None,
            mode,
            look,
            size,
            shaders: None,
            sub_pos: None,
            osd_seen: None,
            online: Online::default(),
            card_closed: false,
            task: None,
            slot: Arc::default(),
            bar: Bar::new(cx),
            volume,
            volume_changed: None,
            volume_slider,
            focus: cx.focus_handle(),
            held: false,
            rem: rems(1.).to_pixels(gpui::px(16.)),
            seen: None,
            _volume,
            _episodes,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn title(&self) -> String {
        format!("{} - Episódio {}", self.anime.title, self.episode)
    }

    pub fn start(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.host.show(true);
        // a demonstração sem vídeo abre direto no fim do episódio
        if self.releases.is_empty() {
            self.ended = true;
            return cx.notify();
        }
        self.chosen = None;
        self.open_release(idx, window, cx);
    }

    fn open_release(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.save_progress(window, cx);
        // o som do anterior continuaria atrás do véu; o `open()` solta a pausa
        if let Some(mpv) = &self.mpv {
            mpv.send(&["set", "pause", "yes"]);
        }
        self.paused_by_panel = false;
        self.drop_layers(window, cx);
        self.drop_thumbs(window, cx);
        self.source = None;
        self.resume = self.pos.filter(|&(pos, dur)| !self.ended && pos < dur - 1.).map(|p| p.0).or(self.resume);
        self.choices = None;
        self.current = idx;
        self.playing = None;
        self.stats = None;
        self.complete = false;
        self.mpv = None;
        self.state = State::default();
        self.pos = None;
        self.ended = false;
        self.trouble = None;
        self.shaders = None;
        self.sub_pos = None;
        self.bar.reset();
        let (shared, url, title) = (self.shared.clone(), self.releases[idx].item.torrent_url.clone(), self.title());
        let watching = self.episode;
        let (episode, target, file, volume, at) = (Some(self.episode), self.target, self.chosen, self.volume, self.resume);
        let ids = ui::episodes::ids(&self.anime);
        let (slot, generation) = (self.slot.clone(), self.slot.request(Some((&url, watching))));
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let s = shared.clone();
            let opened = cx.background_executor().spawn(async move { open(&s, &url, &title, watching, episode, target, &ids, file, volume, at, &slot, generation) }).await;
            let Opened { hash, file, url, mpv, entry, events, complete } = match opened {
                Ok(o) => o,
                Err(e) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        match e.downcast_ref::<NeedFile>() {
                            Some(need) => {
                                this.choices = Some(need.0.clone());
                                this.open_panel(Panel::Files, false, window, cx);
                            }
                            None => this.trouble = Some(Trouble::Open(format!("{e:#}").into())),
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let ok = this.update(cx, |this, cx| {
                this.playing = Some(hash.clone());
                this.file = Some(file);
                this.complete = complete;
                this.source = Some(url);
                this.mpv = Some(mpv.clone());
                this.progress_at = Instant::now();
                this.last_downloaded = 0;
                cx.notify();
                this.auto
            });
            let Ok(mut check_subs) = ok else { return };
            for tick in 1u32.. {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let second = tick.is_multiple_of(10);
                let stats = if second {
                    let (s, h) = (shared.clone(), hash.clone());
                    cx.background_executor().spawn(async move { s.engine.get().and_then(|e| e.stats(&h)) }).await
                } else {
                    None
                };
                let got: Vec<_> = events.try_iter().collect();
                let ended = got.contains(&MpvEvent::EndFile);
                let fell = !ended && got.contains(&MpvEvent::Shutdown);
                let failed = got.into_iter().find_map(|e| match e {
                    MpvEvent::Failed { entry: n, error } if n == entry => Some(error),
                    _ => None,
                });
                let state = mpv.state();
                let go_on = this.update_in(cx, |this, window, cx| {
                    if fell {
                        this.reopen(window, cx);
                        return false;
                    }
                    if let Some(error) = failed {
                        this.fail(error, window, cx);
                        return false;
                    }
                    this.state = state;
                    if let Some(pos) = this.state.time.zip(this.state.duration) {
                        this.pos = Some(pos);
                    }
                    if second {
                        // a lista de faixas só vale com o arquivo tocando
                        if check_subs && this.state.time.is_some() && !this.state.tracks.is_empty() {
                            check_subs = false;
                            if wants_portuguese(this.shared.db.setting("legenda").as_deref())
                                && !mpv::has_sub_lang(&this.state.tracks, PT_LANGS)
                            {
                                this.auto = false;
                                ui::toast("Sem legenda em português neste release. Escolha outro na lista.", window, cx);
                                this.open_panel(Panel::Releases, false, window, cx);
                                if !this.state.pause
                                    && let Some(mpv) = &this.mpv
                                {
                                    mpv.send(&["set", "pause", "yes"]);
                                    this.paused_by_panel = true;
                                }
                            }
                        }
                        if !this.second(stats, window, cx) {
                            return false;
                        }
                    }
                    if ended {
                        this.finish(window, cx);
                    } else if tick.is_multiple_of(50) {
                        this.save_progress(window, cx);
                    }
                    this.frame(window, cx);
                    !ended
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// O mpv caiu no meio do episódio: sobe outro e volta ao último ponto salvo.
    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let again = self.fell_at.replace(Instant::now()).is_some_and(|t| t.elapsed() < FELL_AGAIN);
        if !again {
            return self.open_release(self.current, window, cx);
        }
        self.save_progress(window, cx);
        self.drop_layers(window, cx);
        self.drop_thumbs(window, cx);
        self.playing = None;
        self.file = None;
        self.mpv = None;
        self.trouble = Some(Trouble::Fell);
        self.stop_mpv(false, cx);
        cx.notify();
    }

    /// O mpv não abriu o arquivo: nada é marcado nem salvo.
    fn fail(&mut self, error: String, window: &mut Window, cx: &mut Context<Self>) {
        self.pos = None;
        self.playing = None;
        self.file = None;
        self.mpv = None;
        self.drop_layers(window, cx);
        self.drop_thumbs(window, cx);
        self.state = State::default();
        self.trouble = Some(Trouble::Open(load_error(&error).into()));
        self.stop_mpv(false, cx);
        cx.notify();
    }

    /// Uma vez por segundo: torrent e enxame parado. `false` encerra o laço.
    fn second(&mut self, stats: Option<Stats>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(st) = &stats {
            self.complete |= st.total > 0 && st.downloaded >= st.total;
            if st.downloaded != self.last_downloaded {
                self.last_downloaded = st.downloaded;
                self.progress_at = Instant::now();
            }
            let since = self.progress_at.elapsed();
            if stalled(st, since, WARN_AFTER) {
                self.trouble = Some(Trouble::NoSeeders);
                // abrindo o arquivo (propriedade indisponível) ou sem buffer = o mpv está esperando dado
                if self.state.waiting.unwrap_or(true) && stalled(st, since, STOP_AFTER) {
                    // O mpv só ficaria esperando dado que não vem: para tudo e deixa o aviso com "Trocar release".
                    self.save_progress(window, cx);
                    self.playing = None;
                    self.file = None;
                    self.mpv = None;
                    self.stats = stats;
                    self.stop_mpv(true, cx);
                    cx.notify();
                    return false;
                }
            } else if self.trouble == Some(Trouble::NoSeeders) {
                self.trouble = None;
            }
        }
        self.stats = stats;
        true
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ended = true;
        self.paused_by_panel = false;
        self.drop_layers(window, cx);
        self.drop_thumbs(window, cx);
        // fim de verdade (eof): conta como assistido inteiro
        if let Some((_, dur)) = self.pos {
            self.pos = Some((dur, dur));
        }
        self.save_progress(window, cx);
        self.release_torrent(cx);
        cx.notify();
    }

    /// O que muda sozinho a cada volta do laço.
    fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.frame(self.state.pause, self.state.time, self.state.waiting);
        if self.volume_changed.is_some_and(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.save_volume(cx);
        }
        let bar = self.wants_bar(window, cx);
        if !bar && !self.ended {
            self.host.hide_cursor();
        }
        self.apply_quality();
        self.apply_sub_pos(bar, window);
        self.ask_online(cx);
        self.rearm_card();
        for image in self.thumbs.as_ref().map(Thumbs::take_dead).unwrap_or_default() {
            cx.drop_image(image, Some(window));
        }
        let drawn = self.bar.show(bar, cx.reduce_motion());
        let seen = Seen {
            bar,
            drawn,
            state: bar.then(|| self.state.clone()),
            wait: self.wait(),
            flash: self.bar.flashing(),
            complete: self.complete,
            jump: self.jump(bar),
            card: self.card(cx),
            downloaded: self.downloaded().filter(|_| self.menu == Some(Menu::More)),
            thumbs: self.thumbs.as_ref().filter(|_| self.bar.pointing()).map(Thumbs::version),
        };
        if self.seen.as_ref() != Some(&seen) {
            self.seen = Some(seen);
            cx.notify();
        }
    }

    /// A barra só some com o vídeo tocando, o mouse parado e nada pedindo atenção.
    pub(super) fn wants_bar(&self, window: &Window, cx: &App) -> bool {
        let playing = self.state.time.is_some() && !self.state.pause;
        let on_control = window.focused(cx).is_some_and(|f| f != self.focus);
        !(playing
            && self.bar.may_hide()
            && !on_control
            && self.menu.is_none()
            && self.panel.is_none()
            && self.choices.is_none()
            && self.wait().is_none())
    }

    /// A tela de espera sobre o vídeo, se for o caso.
    pub(super) fn wait(&self) -> Option<Wait> {
        if self.ended {
            return None;
        }
        // tocando do que já chegou não precisa de véu
        // o `time-pos` pode sumir num pulo: "já começou" é o que vale
        let opening = self.playing.is_none() || self.pos.is_none();
        let stopped = opening || self.state.waiting == Some(true);
        if self.choices.is_some() && self.playing.is_none() {
            return Some(Wait::new("Este release tem vários vídeos", None, false));
        }
        match &self.trouble {
            Some(Trouble::Open(e)) => return Some(Wait::new("Não consegui abrir este release", Some(e.clone()), false)),
            Some(Trouble::Fell) => {
                return Some(Wait::new("O player fechou sozinho duas vezes", Some("Escolha outro release.".into()), false));
            }
            Some(Trouble::NoSeeders) if stopped => {
                let detail = Some("Escolha outro para continuar.".into());
                return Some(Wait::new("Ninguém está enviando este release", detail, false));
            }
            _ => {}
        }
        let peers = self.stats.as_ref().filter(|_| !self.complete).map(|st| player_bar::peers_line(st).into());
        if opening {
            Some(Wait::new(format!("Abrindo o episódio {}", self.episode), peers, true))
        } else {
            self.bar.buffering().then(|| Wait::new("Esperando o vídeo chegar", peers, true))
        }
    }

    pub(super) fn can_swap(&self) -> bool {
        self.releases.len() > 1 || !self.other_seasons.is_empty() || self.trouble.is_some() || self.choices.is_some()
    }

    pub(super) fn has_next(&self, cx: &App) -> bool {
        let progress = self.known_entry(cx).flatten().map_or(0, |e| e.progress);
        self.episodes.is_some() && self.episode < self.anime.aired(progress, chrono::Utc::now().timestamp())
    }

    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        mpv.send(&["cycle", "pause"]);
        self.paused_by_panel = false;
        self.bar.stepping = false;
        self.bar.flash(self.state.pause);
        self.bar.poke();
        cx.notify();
    }

    pub(super) fn seek_to(&mut self, to: f64, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        mpv.send(&["seek", &format!("{to:.3}"), "absolute+exact"]);
        self.bar.seek_started(to);
        self.bar.poke();
        cx.notify();
    }

    pub(super) fn skip(&mut self, seconds: i32, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        mpv.send(&["seek", &seconds.to_string(), "relative+exact"]);
        self.bar.seeked();
        self.bar.poke();
        cx.notify();
    }

    fn step(&mut self, command: &str, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        mpv.send(&[command]);
        self.bar.seeked();
        self.bar.step();
        cx.notify();
    }

    pub(super) fn mute(&mut self, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        mpv.send(&["cycle", "mute"]);
        self.bar.poke();
        cx.notify();
    }

    fn set_volume(&mut self, volume: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.volume_slider.update(cx, |s, cx| s.set_value(f32::from(volume), window, cx));
        self.volume_picked(volume, cx);
    }

    fn volume_picked(&mut self, volume: u8, cx: &mut Context<Self>) {
        self.volume = volume;
        self.volume_changed = Some(Instant::now());
        if let Some(mpv) = &self.mpv {
            mpv.send(&["set", "volume", &volume.to_string()]);
            mpv.send(&["set", "mute", "no"]);
        }
        self.bar.poke();
        cx.notify();
    }

    fn save_volume(&mut self, cx: &mut Context<Self>) {
        if self.volume_changed.take().is_some() {
            let (db, volume) = (self.shared.db.clone(), self.volume);
            // shortcut: falha ao gravar só perde o volume escolhido
            cx.background_executor().spawn(async move { db.set_setting("volume", &volume.to_string()) }).detach();
        }
    }

    pub(super) fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // fora deste `update`: quem chama pode ser o próprio `Nagare`
        cx.defer_in(window, |this, window, cx| {
            let on = !window.is_fullscreen();
            let _ = this.root.update(cx, |root, cx| root.set_fullscreen(on, window, cx));
        });
    }

    /// Mouse mexeu, tecla ou Tab: a barra volta.
    pub(crate) fn poke(&mut self, cx: &mut Context<Self>) {
        self.bar.poke();
        cx.notify();
    }

    /// Atalhos do player, sem Ctrl, Alt ou Win. `false` = a tecla não é daqui.
    pub(crate) fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if key == "escape" {
            if self.menu.is_some() {
                self.close_menu(window, cx);
                return true;
            }
            let open = self.panel.is_some();
            self.drop_layers(window, cx);
            return open;
        }
        // com um botão focado pelo Tab, espaço é dele
        if self.ended || (key == "space" && window.focused(cx).is_some_and(|f| f != self.focus)) {
            return false;
        }
        let held = self.held;
        // com um menu aberto as setas são dele; com o foco ainda no vídeo, levam até a opção marcada
        if self.menu.is_some() && matches!(key, "up" | "down" | "left" | "right") {
            if window.focused(cx).is_some_and(|f| f == self.focus) {
                window.focus(&self.menu_focus, cx);
                return true;
            }
            return false;
        }
        // no painel, com o foco numa linha, ↑ ↓ andam na lista
        if self.panel.is_some() && matches!(key, "up" | "down") && window.focused(cx).is_some_and(|f| f != self.focus) {
            self.move_row(key == "down", window, cx);
            return true;
        }
        match key {
            "left" => self.skip(-10, cx),
            "right" => self.skip(10, cx),
            "up" => self.set_volume((self.volume + 5).min(100), window, cx),
            "down" => self.set_volume(self.volume.saturating_sub(5), window, cx),
            "," => self.step("frame-back-step", cx),
            "." => self.step("frame-step", cx),
            "space" | "m" | "n" | "f" | "c" | "e" | "?" | "s" if held => {}
            "e" if self.episodes.is_some() => self.toggle_panel(Panel::Episodes, true, window, cx),
            "c" => self.toggle_menu(Menu::Tracks, true, window, cx),
            "?" => self.toggle_menu(Menu::Keys, true, window, cx),
            "s" => {
                // sem botão na tela, a tecla não faz nada
                if let Some(jump) = self.jump(self.wants_bar(window, cx)) {
                    self.do_jump(jump, cx);
                }
                return true;
            }
            "space" => self.toggle(cx),
            "m" => self.mute(cx),
            "f" => self.toggle_fullscreen(window, cx),
            // fora deste `update`: o próximo episódio mexe no `Nagare`
            "n" => cx.defer_in(window, |this, window, cx| {
                if this.has_next(cx) {
                    this.next_episode(window, cx);
                }
            }),
            _ => return false,
        }
        self.poke(cx);
        true
    }

    fn save_progress(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(hash), Some((pos, dur))) = (self.playing.clone(), self.pos) else { return };
        let (db, id, ep) = (self.shared.db.clone(), self.anime.id, self.episode);
        let saved = cx.background_executor().spawn(async move { db.save_progress(&hash, id, ep, pos, dur) });
        let episodes = self.episodes.clone();
        window
            .spawn(cx, async move |cx| {
                let saved = saved.await;
                let _ = cx.update(|window, cx| match saved {
                    Err(e) => ui::toast(format!("Não consegui salvar o progresso: {e}"), window, cx),
                    // a lista pode já estar na tela (Voltar): a marca de assistido só vale depois de gravar
                    Ok(()) => {
                        if let Some(e) = episodes {
                            e.update(cx, |e, cx| e.refresh_watched(cx));
                        }
                    }
                });
            })
            .detach();
    }

    /// O mpv largou o torrent: volta a valer pro seed e o cache passa pela limpeza.
    fn release_torrent(&mut self, cx: &mut Context<Self>) {
        let (s, hash) = (self.shared.clone(), self.playing.clone());
        cx.background_executor()
            .spawn(async move {
                let Some(engine) = s.engine.get() else { return };
                if let Some(h) = hash {
                    engine.stop_streaming(&h);
                }
                cache::sweep(&s.db, engine, cache::cap_bytes(s.db.cache_cap_gb()));
            })
            .detach();
    }

    /// Para o mpv e solta o torrent que ele tinha (volta a valer pro seed); o cache passa pela limpeza.
    /// `drop_unwatched`: o release foi abandonado (enxame morto), então some se não foi assistido.
    fn stop_mpv(&self, drop_unwatched: bool, cx: &mut Context<Self>) {
        // Um open() ainda em curso vê a geração nova e desiste sozinho.
        self.slot.bump();
        let (s, slot) = (self.shared.clone(), self.slot.clone());
        cx.background_executor()
            .spawn(async move {
                // stop antes do stop_streaming: o mpv não pode continuar puxando o stream escondido
                let hash = slot.unload(|| {
                    if let Some(mpv) = s.player.current() {
                        let _ = mpv.command(&["stop"]);
                    }
                });
                let Some(engine) = s.engine.get() else { return };
                if let Some(h) = hash {
                    if drop_unwatched {
                        drop_release(&s.db, engine, &h);
                    } else {
                        engine.stop_streaming(&h);
                    }
                }
                cache::sweep(&s.db, engine, cache::cap_bytes(s.db.cache_cap_gb()));
            })
            .detach();
    }

    fn drop_thumbs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for image in self.thumbs.take().map(|t| t.take_all()).unwrap_or_default() {
            cx.drop_image(image, Some(window));
        }
    }

    /// A miniatura de `time`; o segundo mpv sobe no primeiro pedido, com o arquivo inteiro no disco.
    pub(super) fn want_thumb(&mut self, time: f64) {
        if !self.complete || self.mpv.is_none() {
            return;
        }
        if self.thumbs.is_none() {
            self.thumbs = self.source.clone().and_then(|url| Thumbs::new(&self.shared.player.exe, url));
        }
        if let Some(thumbs) = &mut self.thumbs {
            thumbs.want(time);
        }
    }

    pub(super) fn thumb(&self, time: f64) -> Option<Arc<gpui::RenderImage>> {
        self.thumbs.as_ref()?.nearest(time)
    }

    /// Voltar da pessoa: sai também da tela cheia em que ela entrou aqui dentro.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.root.update(cx, |root, cx| root.leave_player_fullscreen(window, cx));
        self.leave(window, cx);
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_volume(cx);
        if !self.ended && self.pos.is_some_and(|(pos, dur)| db::watched(pos, dur)) {
            self.ask_later(cx);
        }
        self.task = None;
        self.drop_thumbs(window, cx);
        // voltou enquanto procurava: senão um player abriria sozinho na página
        if let Some(e) = &self.episodes {
            e.update(cx, |e, cx| e.cancel_search(cx));
        }
        self.save_progress(window, cx);
        self.playing = None;
        self.stop_mpv(false, cx);
        let _ = self.root.update(cx, |root, cx| root.close_player(window, cx));
    }

    fn ask_later(&self, cx: &mut Context<Self>) {
        let episode = self.episode;
        if let Some(e) = &self.episodes {
            e.update(cx, |e, cx| e.ask_about(episode, cx));
        }
    }

    pub(super) fn known_entry(&self, cx: &App) -> Option<Option<ListEntry>> {
        match &self.episodes {
            Some(e) => e.read(cx).known_entry(cx),
            None => {
                let session = self.shared.session.read(cx);
                session.data().is_some().then(|| session.entry(self.anime.id))
            }
        }
    }

    /// Só chamar a partir de um clique da pessoa: escreve na conta dela.
    pub(super) fn mark_seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(before) = self.known_entry(cx) else { return };
        let (shared, anime) = (self.shared.clone(), self.anime.clone());
        let change = anilist::mark(before, self.episode, anime.episodes);
        self.shared.session.update(cx, |s, cx| s.save(&shared, anime, before, change, window, cx));
        // se não salvar, a página do anime pergunta de novo
        self.ask_later(cx);
    }

    /// O que dá para oferecer no fim: (marcar como visto, há próximo). Vale para a tela de fim e o cartão.
    pub(super) fn offer(&self, cx: &App) -> (bool, bool) {
        (self.anime.id > 0 && ask_seen(self.known_entry(cx), self.episode), self.has_next(cx))
    }

    fn finished(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let (n, next) = (self.episode, self.episode + 1);
        let (ask, has_next) = self.offer(cx);
        let after = self
            .anime
            .next_airing
            .filter(|a| a.episode == next && a.airing_at > now)
            .and_then(|a| date::date_time(a.airing_at, chrono::Datelike::year(&Local::now()), &Local));
        let subtitle = match after {
            _ if has_next => self.anime.title.clone(),
            Some(when) => format!("{}. O episódio {next} sai {when}.", self.anime.title),
            None if self.anime.episodes == Some(n) => format!("{}. Este foi o último episódio.", self.anime.title),
            None => self.anime.title.clone(),
        };
        let tall = |b: Button| b.h(rems(2.75)).px(rems(1.375));
        let mut actions = Vec::new();
        if ask && has_next {
            let follow = shape::primary("marcar-ver", cx).label(format!("Marcar e ver o {next}")).on_click(cx.listener(|this, _, window, cx| {
                this.mark_seen(window, cx);
                this.next_episode(window, cx);
            }));
            actions.push(tall(follow));
        }
        if ask {
            let only = if has_next { shape::button("so-marcar", cx).label("Só marcar") } else { shape::primary("so-marcar", cx).label("Marcar como visto") };
            actions.push(tall(only.on_click(cx.listener(|this, _, window, cx| {
                this.mark_seen(window, cx);
                this.back(window, cx);
            }))));
        } else if has_next {
            let follow = shape::primary("ver-proximo", cx).label(format!("Ver o {next}"));
            actions.push(tall(follow.on_click(cx.listener(|this, _, window, cx| this.next_episode(window, cx)))));
        }
        let leave = shape::ghost("agora-nao", cx).label(if ask { "Agora não" } else { "Voltar" });
        actions.push(tall(leave.on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))));

        let title = if ask { format!("Marcar o episódio {n} como visto?") } else { format!("Episódio {n} terminado") };
        let text = div()
            .relative()
            .flex_1()
            .min_w_0()
            .max_w(rems(if has_next { 28. } else { 30. }))
            .flex()
            .flex_col()
            .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.75)).line_height(rems(2.)).child(title))
            .child(div().mt_2().mb(rems(1.5)).text_color(p.suave).child(subtitle))
            .child(div().flex().flex_wrap().gap_2().children(actions));

        let preview = has_next.then(|| {
            let (image, name) = self.episodes.as_ref().map(|e| e.read(cx).episode_art(next)).unwrap_or_default();
            let color = theme::tinta(self.anime.color.as_deref());
            let url = image.unwrap_or_default();
            let picture = art::picture(&self.shared.art, &url, color, rems(24.), rems(13.5), rems(0.875), window, cx);
            shell::item("seguinte", rems(0.875), cx)
                .relative()
                .flex_none()
                .w(rems(24.25))
                .on_click(cx.listener(|this, _, window, cx| this.next_episode(window, cx)))
                .child(picture)
                .child(div().mt(rems(0.625)).font_weight(FontWeight::SEMIBOLD).child(format!("Episódio {next}")))
                .children(name.map(|t| div().text_size(rems(0.875)).text_color(p.suave).child(t)))
        });

        let view = window.viewport_size();
        let request = art::Request {
            url: self.anime.cover_medium.clone(),
            kind: art::Kind::Backdrop(art::Blur { radius: 112., saturation: 1.4, brightness: 0.4 }),
            width: f32::from(view.width),
            height: f32::from(view.height),
            radius: 0.,
        };
        let backdrop = self.shared.art.update(cx, |art, cx| art.get(request, window, cx));
        let card = shape::surface(rems(1.25), p.cartao, p.contorno, None)
            .flex()
            .items_center()
            .justify_center()
            .gap(rems(2.))
            .p(rems(1.5))
            .pl(rems(2.))
            .max_w_full()
            .child(text.w(rems(28.)))
            .children(preview);
        div()
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(rems(2.))
            .bg(p.painel)
            .children(backdrop.map(|image| img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
            .child(card)
            .children(self.searching_pill())
            .into_any_element()
    }

    pub(super) fn next_episode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_episode(self.episode + 1, window, cx);
    }

    /// A página procura e o vídeo atual continua; achando, `switch` troca aqui mesmo.
    pub(super) fn request_episode(&mut self, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(episodes) = self.episodes.clone() else { return };
        // fora deste `update`: na demonstração a resposta é na hora e volta para este player
        window.defer(cx, move |window, cx| episodes.update(cx, |e, cx| e.play(episode, window, cx)));
    }

    pub fn is_for(&self, page: &Entity<EpisodesView>) -> bool {
        self.episodes.as_ref() == Some(page)
    }

    pub fn switch(
        &mut self,
        episode: u32,
        target: Option<EpKey>,
        releases: Vec<Candidate>,
        other_seasons: Vec<Candidate>,
        idx: usize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mpv) = &self.mpv {
            mpv.send(&["set", "pause", "yes"]);
        }
        if !self.ended && self.pos.is_some_and(|(pos, dur)| db::watched(pos, dur)) {
            self.ask_later(cx);
        }
        // com o número do episódio antigo, antes de trocar os dados
        self.save_progress(window, cx);
        (self.playing, self.pos, self.resume) = (None, None, None);
        (self.episode, self.target, self.auto) = (episode, target, auto);
        (self.releases, self.other_seasons) = (releases, other_seasons);
        (self.chosen, self.fell_at, self.searching, self.seen) = (None, None, None, None);
        (self.online, self.card_closed) = (Online::default(), false);
        self.open_release(idx, window, cx);
    }

    /// "Procurando o episódio 11", abaixo do topo.
    pub(super) fn searching_pill(&self) -> Option<gpui::Div> {
        let episode = self.searching?;
        let pill = div()
            .px(rems(1.1))
            .py(rems(0.45))
            .rounded_full()
            .bg(gpui::black().opacity(0.72))
            .text_color(white())
            .font_weight(FontWeight::SEMIBOLD)
            .child(format!("Procurando o episódio {episode}"));
        Some(div().absolute().left_0().right(rems(self.side())).top(rems(4.5)).flex().justify_center().child(pill))
    }

    pub(super) fn file_name(&self) -> Option<&str> {
        self.file.as_deref()
    }

    /// Release escolhido no painel.
    pub(super) fn pick_release(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        // o que já toca só fecha o painel
        if idx == self.current && self.mpv.is_some() {
            return self.drop_layers(window, cx);
        }
        self.auto = false;
        self.chosen = None;
        self.open_release(idx, window, cx);
    }

    pub(super) fn pick_file(&mut self, file: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = Some(file);
        self.open_release(self.current, window, cx);
    }

    pub(super) fn add_other_seasons(&mut self, cx: &mut Context<Self>) {
        let more = std::mem::take(&mut self.other_seasons);
        self.releases.extend(more);
        cx.notify();
    }

    pub(super) fn other_seasons(&self) -> usize {
        self.other_seasons.len()
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rem = window.rem_size();
        let root = div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, _| this.held = e.is_held))
            .child(self.video_area(cx));
        if self.ended {
            // a tela de fim é opaca: o topo vai por cima dela
            let finished = self.finished(window, cx);
            let top = self.top(window, cx);
            root.child(div().absolute().inset_0().child(finished).child(top))
        } else {
            let layers = self.overlay(window, cx);
            root.text_color(white()).children(layers)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_byte_novo_avisa_aos_20_s_e_para_o_mpv_so_aos_60_s() {
        let st = |downloaded, peers| Stats { downloaded, uploaded: 0, total: 100, peers, down_bps: 0 };
        let s = Duration::from_secs;
        let (warn, stop) = (|st: &Stats, t| stalled(st, t, WARN_AFTER), |st: &Stats, t| stalled(st, t, STOP_AFTER));
        // 0 seeders: aviso depois de 20 s, parar só depois de 60 s
        assert!(!warn(&st(0, 0), s(20)));
        assert!(warn(&st(0, 0), s(21)));
        assert!(!stop(&st(0, 0), s(21)));
        assert!(stop(&st(0, 0), s(61)));
        // começo lento (1º byte aos 25 s com DHT frio) ou seek num enxame lento: avisa, não para
        assert!(warn(&st(0, 3), s(25)) && !stop(&st(0, 3), s(25)));
        assert!(warn(&st(40, 3), s(45)) && !stop(&st(40, 3), s(45)));
        // peers que conectam e nunca mandam nada, no começo ou no meio: para depois de 60 s
        assert!(stop(&st(0, 3), s(61)));
        assert!(stop(&st(40, 3), s(61)));
        // completo nunca está parado
        assert!(!warn(&st(100, 0), s(120)) && !stop(&st(100, 0), s(120)));
    }

    #[test]
    fn open_atrasado_nao_carrega_depois_do_voltar() {
        let slot = Slot::default();
        let g1 = slot.bump();
        // Voltar chega antes do open terminar
        slot.bump();
        assert_eq!(slot.unload(|| {}), None);
        let mut ran = false;
        assert!(slot.load_if_current(g1, "a", 1, || { ran = true; Ok(()) }).unwrap().is_none());
        assert!(!ran);
        assert_eq!(slot.unload(|| {}), None);
    }

    #[test]
    fn troca_rapida_so_o_ultimo_carrega_e_voltar_solta_o_carregado() {
        let slot = Slot::default();
        let (g1, g2) = (slot.bump(), slot.bump());
        assert_eq!(slot.load_if_current(g2, "b", 1, || Ok(())).unwrap(), Some(None));
        assert!(slot.load_if_current(g1, "a", 1, || Ok(())).unwrap().is_none());
        let mut stopped = false;
        assert_eq!(slot.unload(|| stopped = true).as_deref(), Some("b"));
        assert!(stopped);
        // erro no load: nada anotado
        let g3 = slot.bump();
        assert!(slot.load_if_current(g3, "c", 1, || anyhow::bail!("mpv")).is_err());
        assert_eq!(slot.unload(|| {}), None);
    }

    #[test]
    fn carregar_devolve_o_hash_que_estava_carregado() {
        let slot = Slot::default();
        let g1 = slot.request(Some(("u1", 1)));
        assert_eq!(slot.load_if_current(g1, "a", 1, || Ok(())).unwrap(), Some(None));
        let g2 = slot.request(Some(("u2", 1)));
        assert_eq!(slot.load_if_current(g2, "b", 1, || Ok(())).unwrap(), Some(Some(("a".to_string(), 1))));
    }

    #[test]
    fn open_substituido_so_larga_o_que_nao_e_do_pedido_atual() {
        let slot = Slot::default();
        let g1 = slot.request(Some(("u1", 1)));
        slot.load_if_current(g1, "a", 1, || Ok(())).unwrap();
        slot.request(Some(("u2", 1)));
        // outro release em curso: o antigo (u3, hash c) pode ir; o carregado (a) e o do pedido atual (u2) não
        assert!(slot.can_drop("c", "u3"));
        assert!(!slot.can_drop("a", "u1"));
        assert!(!slot.can_drop("b", "u2"));
        // Voltar: nada é pedido, só o carregado fica
        slot.bump();
        assert!(slot.can_drop("b", "u2"));
        assert!(!slot.can_drop("a", "u1"));
    }

    #[test]
    fn trocar_de_episodio_nao_apaga_e_no_mesmo_pacote_nada_e_solto() {
        use Leftover::*;
        assert_eq!(leftover("a", 10, Some("b"), Some(11)), Stop);
        assert_eq!(leftover("a", 10, Some("a"), Some(11)), Keep);
        // "Trocar release" no mesmo episódio continua largando o que não foi visto
        assert_eq!(leftover("a", 10, Some("b"), Some(10)), Drop);
        assert_eq!(leftover("a", 10, Some("a"), Some(10)), Keep);
        // open() substituído: por outro episódio só para; pelo Voltar, como antes
        assert_eq!(leftover("a", 11, None, Some(12)), Stop);
        assert_eq!(leftover("a", 11, None, None), Drop);
    }

    #[test]
    fn aviso_de_legenda_so_para_quem_quer_portugues() {
        assert!(wants_portuguese(None) && wants_portuguese(Some("pt-BR")) && wants_portuguese(Some("por")));
        assert!(!wants_portuguese(Some("no")) && !wants_portuguese(Some("eng")));
    }

    #[test]
    fn erro_do_mpv_em_portugues() {
        assert_eq!(load_error("unrecognized file format"), "O arquivo está com defeito ou não é um vídeo.");
        assert_eq!(load_error("no audio or video data played"), "O arquivo está com defeito ou não é um vídeo.");
        assert_eq!(load_error("loading failed"), "O arquivo não abriu.");
    }

    #[test]
    fn largar_release_so_apaga_o_que_nao_foi_assistido() {
        let dir = std::env::temp_dir().join(format!("nagare-drop-release-{}", std::process::id()));
        let engine = Engine::start(dir.clone(), false).unwrap();
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (novo, visto) = ("0123456789abcdef0123456789abcdef01234567", "89abcdef0123456789abcdef0123456789abcdef");
        db.record_size(novo, 100).unwrap();
        db.record_size(visto, 100).unwrap();
        db.save_progress(novo, 1, 1, 100., 1000.).unwrap();
        db.save_progress(visto, 1, 2, 990., 1000.).unwrap();
        drop_release(&db, &engine, novo);
        drop_release(&db, &engine, visto);
        let hashes: Vec<_> = db.cache_entries(&[]).into_iter().map(|e| e.info_hash).collect();
        assert_eq!(hashes, [visto]);
        // o progresso do abandonado fica
        assert!(db.progress(novo, 1).is_some());
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }
}
