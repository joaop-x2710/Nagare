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
    AnyElement, App, Bounds, Context, Entity, FontWeight, ObjectFit, Pixels, SharedString, Task, WeakEntity, Window, canvas, div, img,
    prelude::*, rems,
};
use gpui_component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};

use crate::{
    anilist::{self, ListEntry},
    app::{Nagare, Shared},
    cache, date,
    db::{self, Db},
    meta::{Anime, EpKey},
    nyaa::Candidate,
    player::{host::Host, mpv::{Mpv, MpvEvent}},
    session::ask_seen,
    torrent::{Engine, NeedFile, Stats},
    ui::{
        self, art,
        episodes::{EpisodesView, display_order, release_row},
        shape, shell,
        theme::{self, Paleta},
    },
};

const ROUNDED: &str = "Rounded Mplus 1c";
const PT_LANGS: &[&str] = &["por", "pt", "pt-br", "ptb", "pob"];
const NO_SEEDERS: &str = "Sem seeders agora. Escolha outro release.";
/// Sem byte novo por esse tempo (0 seeders ou peers que conectam e não mandam nada): só avisa.
/// Um enxame de teste com 2 a 3 seeders leva até ~14 s pro 1º byte.
const WARN_AFTER: Duration = Duration::from_secs(20);
/// Nenhum byte por 1 min = enxame morto, não lento: aí sim o mpv para (se estiver esperando dado).
/// Vale pro 1º byte e pro meio: num seek em enxame lento alguma peça chega nesse tempo.
/// É o mesmo prazo do `network-timeout` do mpv.
const STOP_AFTER: Duration = Duration::from_secs(60);
/// O mpv caiu de novo dentro desse tempo: o problema é o arquivo ou a placa, reabrir não resolve.
const FELL_AGAIN: Duration = Duration::from_secs(60);

/// Incompleto e sem progresso há mais de `limit`.
fn stalled(st: &Stats, since_progress: Duration, limit: Duration) -> bool {
    !(st.total > 0 && st.downloaded >= st.total) && since_progress > limit
}

pub struct PlayerView {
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
    current: usize,
    /// info_hash do que o mpv está tocando.
    playing: Option<String>,
    /// Nome do arquivo tocando, pra lista de releases.
    file: Option<String>,
    stats: Option<Stats>,
    /// Último (time-pos, duration) lido do mpv.
    pos: Option<(f64, f64)>,
    /// Quando o `downloaded` mudou pela última vez (ou o release abriu), e o valor visto.
    progress_at: Instant,
    last_downloaded: u64,
    status: Option<SharedString>,
    /// Arquivo escolhido na mão dentro de um batch (zera ao trocar de release).
    chosen: Option<usize>,
    /// Vídeos do batch quando nenhum arquivo bateu com o episódio: o usuário escolhe um.
    choices: Option<Vec<(usize, String, u64)>>,
    fell_at: Option<Instant>,
    thumbs_on: bool,
    ended: bool,
    picking: bool,
    // Abrir + laço de 1 s; trocar ou soltar cancela.
    task: Option<Task<()>>,
    slot: Arc<Slot>,
}

/// O que o mpv tem carregado. O `open()` roda no background e não é cancelado quando a tarefa da UI cai:
/// cada abrir ou Voltar sobe a geração, e o `open()` só carrega no mpv se ainda for o pedido atual.
/// Conferir a geração, carregar e anotar o hash acontecem sob o mesmo lock que o Voltar usa pro `stop`.
#[derive(Default)]
struct Slot {
    generation: AtomicU64,
    loaded: Mutex<Option<String>>,
    /// .torrent do pedido atual (`None` depois do Voltar): um open() substituído não larga o mesmo release.
    want: Mutex<Option<String>>,
}

impl Slot {
    /// Novo pedido (abrir ou Voltar): o que estiver em curso deixa de ser o atual.
    fn bump(&self) -> u64 {
        self.request(None)
    }

    /// Como `bump`, anotando o .torrent pedido.
    fn request(&self, url: Option<&str>) -> u64 {
        let mut want = self.want.lock().unwrap();
        *want = url.map(str::to_owned);
        self.generation.fetch_add(1, SeqCst) + 1
    }

    /// Roda `load` e anota `hash` só se `generation` ainda é o pedido atual.
    /// `None` = substituído, nada rodou. `Some(antes)` = carregou, e `antes` é o hash que estava carregado.
    fn load_if_current(
        &self,
        generation: u64,
        hash: &str,
        load: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<Option<Option<String>>> {
        let mut loaded = self.loaded.lock().unwrap();
        if self.generation.load(SeqCst) != generation {
            return Ok(None);
        }
        load()?;
        Ok(Some(loaded.replace(hash.to_owned())))
    }

    /// `hash` (aberto pelo .torrent `url`) que não vai tocar pode ir embora? Não se o mpv o tem carregado
    /// ou se o pedido atual é o mesmo release.
    fn can_drop(&self, hash: &str, url: &str) -> bool {
        self.want.lock().unwrap().as_deref() != Some(url) && self.loaded.lock().unwrap().as_deref() != Some(hash)
    }

    /// Para o mpv (`stop`) sem deixar um `load_if_current` passar no meio, e devolve o hash que estava carregado.
    fn unload(&self, stop: impl FnOnce()) -> Option<String> {
        let mut loaded = self.loaded.lock().unwrap();
        stop();
        loaded.take()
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

struct Opened {
    hash: String,
    file: String,
    mpv: Arc<Mpv>,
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
    slot: &Slot,
    generation: u64,
) -> anyhow::Result<Opened> {
    if shared.demo {
        let mpv = shared.player.open()?;
        let events = mpv.events();
        mpv.load(torrent_url, title, shared.db.progress("demo", watching).map(|(pos, _)| pos))?;
        return Ok(Opened { hash: "demo".into(), file: torrent_url.into(), mpv, events, complete: true });
    }
    let engine = shared.engine.get().context("O torrent ainda está iniciando. Tenta de novo em instantes.")?;
    let mpv = shared.player.open()?;
    let s = engine.play(torrent_url, episode, target, ids, file)?;
    let start = shared.db.progress(&s.info_hash, watching).filter(|_| !shared.db.is_watched(&s.info_hash, watching)).map(|(pos, _)| pos);
    let complete = engine.stats(&s.info_hash).is_some_and(|st| st.total > 0 && st.downloaded >= st.total);
    let events = mpv.events();
    let loaded = slot.load_if_current(generation, &s.info_hash, || {
        // thumbfast só com o arquivo inteiro no disco (decisão do autor): baixando, o 2º mpv dele puxaria peças.
        mpv.command(&["script-message", "nagare-thumbs", if complete { "yes" } else { "no" }])?;
        mpv.command(&["set", "pause", "no"])?;
        mpv.load(&s.url, title, start)
    });
    let Ok(Some(before)) = loaded else {
        // Voltar ou outro release veio antes (ou o mpv recusou): este não toca.
        if slot.can_drop(&s.info_hash, torrent_url) {
            drop_release(&shared.db, engine, &s.info_hash);
        }
        loaded?;
        bail!("pedido substituído");
    };
    // shortcut: erro aqui só tira o torrent da conta do teto do cache; avisar se aparecer
    let _ = shared.db.record_size(&s.info_hash, s.total_bytes);
    // "Trocar release": o que tocava antes saiu do mpv
    if let Some(prev) = before.filter(|p| *p != s.info_hash) {
        drop_release(&shared.db, engine, &prev);
    }
    cache::sweep(&shared.db, engine, cache::cap_bytes(shared.db.cache_cap_gb()));
    Ok(Opened { hash: s.info_hash, file: s.file_name, mpv, events, complete })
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
    ) -> Self {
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
            pos: None,
            progress_at: Instant::now(),
            last_downloaded: 0,
            status: None,
            chosen: None,
            choices: None,
            fell_at: None,
            thumbs_on: false,
            ended: false,
            picking: false,
            task: None,
            slot: Arc::default(),
        }
    }

    fn title(&self) -> String {
        format!("{} - Episódio {}", self.anime.title, self.episode)
    }

    pub fn start(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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
        self.choices = None;
        self.current = idx;
        self.playing = None;
        self.stats = None;
        self.pos = None;
        self.ended = false;
        self.picking = false;
        self.status = Some("Abrindo o release...".into());
        self.host.show(true);
        let (shared, url, title) = (self.shared.clone(), self.releases[idx].item.torrent_url.clone(), self.title());
        let watching = self.episode;
        let (episode, target, file) = (Some(self.episode), self.target, self.chosen);
        let ids = ui::episodes::ids(&self.anime);
        let (slot, generation) = (self.slot.clone(), self.slot.request(Some(&url)));
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let s = shared.clone();
            let opened = cx.background_executor().spawn(async move { open(&s, &url, &title, watching, episode, target, &ids, file, &slot, generation) }).await;
            let Opened { hash, file, mpv, events, complete } = match opened {
                Ok(o) => o,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        match e.downcast_ref::<NeedFile>() {
                            Some(need) => {
                                this.choices = Some(need.0.clone());
                                this.status = None;
                                this.host.show(false);
                            }
                            None => this.status = Some(format!("{e:#}").into()),
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let ok = this.update(cx, |this, cx| {
                this.playing = Some(hash.clone());
                this.file = Some(file);
                this.thumbs_on = complete;
                this.status = None;
                this.progress_at = Instant::now();
                this.last_downloaded = 0;
                cx.notify();
                this.auto
            });
            let Ok(mut check_subs) = ok else { return };
            for tick in 1u32.. {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let (s, h, mpv, check) = (shared.clone(), hash.clone(), mpv.clone(), check_subs);
                let (stats, pos, waiting, subs) = cx
                    .background_executor()
                    .spawn(async move {
                        let pos = mpv.time_pos().zip(mpv.duration());
                        // abrindo o arquivo (propriedade indisponível) ou sem buffer = o mpv está esperando dado
                        let waiting = mpv
                            .command(&["get_property", "paused-for-cache"])
                            .ok()
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        let subs = if check && pos.is_some() { mpv.has_sub_lang(PT_LANGS) } else { None };
                        (s.engine.get().and_then(|e| e.stats(&h)), pos, waiting, subs)
                    })
                    .await;
                let got: Vec<_> = events.try_iter().collect();
                let ended = got.contains(&MpvEvent::EndFile);
                let fell = !ended && got.contains(&MpvEvent::Shutdown);
                check_subs &= subs.is_none();
                let go_on = this.update_in(cx, |this, window, cx| {
                    if fell {
                        this.reopen(window, cx);
                        return false;
                    }
                    if subs == Some(false) {
                        this.auto = false;
                        ui::toast("Sem legenda em português neste release. Escolha outro na lista.", window, cx);
                        this.set_picking(true, cx);
                    }
                    this.tick(stats, pos, waiting, ended, tick, window, cx)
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
        self.playing = None;
        self.file = None;
        self.host.show(false);
        self.status = Some("O player fechou sozinho duas vezes. Escolha outro release.".into());
        self.stop_mpv(false, cx);
        cx.notify();
    }

    /// Uma volta do laço de 1 s. `false` encerra o laço (fim do episódio).
    fn tick(
        &mut self,
        stats: Option<Stats>,
        pos: Option<(f64, f64)>,
        waiting: bool,
        ended: bool,
        tick: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if pos.is_some() {
            self.pos = pos;
        }
        if let Some(st) = &stats {
            if !self.thumbs_on && st.total > 0 && st.downloaded >= st.total {
                self.thumbs_on = true;
                let s = self.shared.clone();
                cx.background_executor()
                    .spawn(async move {
                        if let Some(mpv) = s.player.current() {
                            let _ = mpv.command(&["script-message", "nagare-thumbs", "yes"]);
                        }
                    })
                    .detach();
            }
            if st.downloaded != self.last_downloaded {
                self.last_downloaded = st.downloaded;
                self.progress_at = Instant::now();
            }
            let since = self.progress_at.elapsed();
            if stalled(st, since, WARN_AFTER) {
                self.status = Some(NO_SEEDERS.into());
                if waiting && stalled(st, since, STOP_AFTER) {
                    // O mpv só ficaria esperando dado que não vem: para tudo e deixa o aviso com "Trocar release".
                    self.save_progress(window, cx);
                    self.playing = None;
                    self.file = None;
                    self.stats = stats;
                    // sem o host, a área fica preta (não a tela "arraste arquivos" do mpv ocioso)
                    self.host.show(false);
                    self.stop_mpv(true, cx);
                    cx.notify();
                    return false;
                }
            } else if self.status.as_deref() == Some(NO_SEEDERS) {
                self.status = None;
            }
        }
        self.stats = stats;
        if ended {
            self.ended = true;
            self.picking = false;
            // o mpv fica por cima de tudo: a pergunta só aparece com ele escondido
            self.host.show(false);
            self.host.focus_parent();
            // fim de verdade (eof): conta como assistido inteiro
            if let Some((_, dur)) = self.pos {
                self.pos = Some((dur, dur));
            }
            self.save_progress(window, cx);
            self.release_torrent(cx);
        } else if tick.is_multiple_of(5) {
            self.save_progress(window, cx);
        }
        cx.notify();
        !ended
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

    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ended && self.pos.is_some_and(|(pos, dur)| db::watched(pos, dur)) {
            self.ask_later(cx);
        }
        self.task = None;
        self.host.show(false);
        self.save_progress(window, cx);
        self.playing = None;
        self.stop_mpv(false, cx);
        let _ = self.root.update(cx, |root, cx| root.close_player(cx));
    }

    fn ask_later(&self, cx: &mut Context<Self>) {
        let episode = self.episode;
        if let Some(e) = &self.episodes {
            e.update(cx, |e, cx| e.ask_about(episode, cx));
        }
    }

    fn known_entry(&self, cx: &App) -> Option<Option<ListEntry>> {
        match &self.episodes {
            Some(e) => e.read(cx).known_entry(cx),
            None => {
                let session = self.shared.session.read(cx);
                session.data().is_some().then(|| session.entry(self.anime.id))
            }
        }
    }

    /// Só chamar a partir de um clique da pessoa: escreve na conta dela.
    fn mark_seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(before) = self.known_entry(cx) else { return };
        let (shared, anime) = (self.shared.clone(), self.anime.clone());
        let change = anilist::mark(before, self.episode, anime.episodes);
        self.shared.session.update(cx, |s, cx| s.save(&shared, anime, before, change, window, cx));
        // se não salvar, a página do anime pergunta de novo
        self.ask_later(cx);
    }

    fn finished(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let (n, next) = (self.episode, self.episode + 1);
        let entry = self.known_entry(cx);
        let ask = self.anime.id > 0 && ask_seen(entry, n);
        let progress = entry.flatten().map_or(0, |e| e.progress);
        let has_next = self.episodes.is_some() && next <= self.anime.aired(progress, now);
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

        let rem = f32::from(window.rem_size());
        let view = window.viewport_size();
        let request = art::Request {
            url: self.anime.cover_medium.clone(),
            kind: art::Kind::Backdrop(art::Blur { radius: 112., saturation: 1.4, brightness: 0.4 }),
            width: f32::from(view.width),
            height: f32::from(view.height) - 3.5 * rem,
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
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .p(rems(2.))
            .bg(p.painel)
            .children(backdrop.map(|image| img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
            .child(card)
            .into_any_element()
    }

    fn next_episode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.episode + 1;
        let episodes = self.episodes.clone();
        self.back(window, cx);
        if let Some(e) = episodes {
            e.update(cx, |e, cx| e.play(next, window, cx));
        }
    }

    fn set_picking(&mut self, picking: bool, cx: &mut Context<Self>) {
        self.picking = picking;
        self.host.show(!picking && self.choices.is_none());
        let s = self.shared.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(mpv) = s.player.current() {
                    let _ = mpv.command(&["set", "pause", if picking { "yes" } else { "no" }]);
                }
            })
            .detach();
        cx.notify();
    }

    fn info(&self) -> String {
        let Some(st) = &self.stats else { return String::new() };
        let pct = (st.downloaded * 100).checked_div(st.total).unwrap_or(0);
        let mbs = format!("{:.1}", st.down_bps as f64 / 1_000_000.).replace('.', ",");
        format!("{} peers · {mbs} MB/s · {pct}%", st.peers)
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ended = self.ended && !self.picking && self.choices.is_none();
        let finished = ended.then(|| self.finished(window, cx));
        let t = cx.theme();
        // o que é clicável precisa de `occlude` pra não arrastar a janela
        let over_drag = |b: Button| div().occlude().child(b);
        let fullscreen = window.is_fullscreen();
        let bar = div()
            .relative()
            .h(rems(3.5))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .bg(Paleta::get(cx).moldura)
            .child(shell::drag_area())
            .child(over_drag(Button::new("voltar").ghost().label("Voltar").on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))))
            .child(div().flex_1().min_w_0().text_ellipsis().child(self.title()))
            .children(self.status.clone().map(|s| div().text_sm().text_color(t.warning).child(s)))
            .child(div().text_sm().text_color(t.muted_foreground).child(self.info()))
            .when(!self.ended && (self.releases.len() > 1 || !self.other_seasons.is_empty() || self.status.is_some() || self.choices.is_some()), |d| {
                d.child(over_drag(Button::new("trocar").ghost().label("Trocar release").on_click(cx.listener(|this, _, _, cx| {
                    let p = !this.picking;
                    this.set_picking(p, cx);
                }))))
            })
            .when(!fullscreen, |d| d.child(shell::window_buttons(window, cx)));
        let body = if let Some(finished) = finished {
            finished
        } else if self.picking {
            let rows = display_order(&self.releases).into_iter().map(|i| {
                div()
                    .id(("release", i))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.auto = false;
                        this.start(i, window, cx)
                    }))
                    .child(release_row(&self.releases[i], i == self.current, cx))
            });
            let outras = (!self.other_seasons.is_empty()).then(|| {
                Button::new("outras-temporadas")
                    .ghost()
                    .label(format!("Mostrar outras temporadas ({})", self.other_seasons.len()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let outras = std::mem::take(&mut this.other_seasons);
                        this.releases.extend(outras);
                        cx.notify();
                    }))
            });
            div()
                .id("releases")
                .flex_1()
                .p_4()
                .overflow_y_scroll()
                .children(self.file.clone().map(|f| div().pb_3().text_sm().text_color(t.muted_foreground).child(format!("Tocando: {f}"))))
                .children(rows)
                .children(outras)
                .into_any_element()
        } else if let Some(files) = &self.choices {
            let rows = files.iter().map(|(i, name, size)| {
                let i = *i;
                div()
                    .id(("arquivo", i))
                    .flex()
                    .gap_4()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(t.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.chosen = Some(i);
                        this.open_release(this.current, window, cx);
                    }))
                    .child(div().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name.clone()))
                    .child(div().text_color(t.muted_foreground).child(format!("{} MB", size / 1_000_000)))
            });
            div()
                .id("arquivos")
                .flex_1()
                .p_4()
                .overflow_y_scroll()
                .child(div().pb_3().text_lg().child(format!("Qual arquivo é o episódio {}?", self.episode)))
                .children(rows)
                .into_any_element()
        } else {
            let host = self.host.clone();
            // O host (janela Win32 do mpv) segue o retângulo desta área, em pixels físicos.
            div()
                .flex_1()
                .bg(gpui::black())
                .child(
                    canvas(
                        move |b: Bounds<Pixels>, window, _| {
                            let s = window.scale_factor();
                            let p = |v: Pixels| (f32::from(v) * s).round() as i32;
                            host.set_bounds(p(b.origin.x), p(b.origin.y), p(b.size.width), p(b.size.height));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        };
        let video = !self.ended && !self.picking && self.choices.is_none();
        div().size_full().flex().flex_col().when(!(video && fullscreen), |d| d.child(bar)).child(body)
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
        assert!(slot.load_if_current(g1, "a", || { ran = true; Ok(()) }).unwrap().is_none());
        assert!(!ran);
        assert_eq!(slot.unload(|| {}), None);
    }

    #[test]
    fn troca_rapida_so_o_ultimo_carrega_e_voltar_solta_o_carregado() {
        let slot = Slot::default();
        let (g1, g2) = (slot.bump(), slot.bump());
        assert_eq!(slot.load_if_current(g2, "b", || Ok(())).unwrap(), Some(None));
        assert!(slot.load_if_current(g1, "a", || Ok(())).unwrap().is_none());
        let mut stopped = false;
        assert_eq!(slot.unload(|| stopped = true).as_deref(), Some("b"));
        assert!(stopped);
        // erro no load: nada anotado
        let g3 = slot.bump();
        assert!(slot.load_if_current(g3, "c", || anyhow::bail!("mpv")).is_err());
        assert_eq!(slot.unload(|| {}), None);
    }

    #[test]
    fn carregar_devolve_o_hash_que_estava_carregado() {
        let slot = Slot::default();
        let g1 = slot.request(Some("u1"));
        assert_eq!(slot.load_if_current(g1, "a", || Ok(())).unwrap(), Some(None));
        let g2 = slot.request(Some("u2"));
        assert_eq!(slot.load_if_current(g2, "b", || Ok(())).unwrap(), Some(Some("a".to_string())));
    }

    #[test]
    fn open_substituido_so_larga_o_que_nao_e_do_pedido_atual() {
        let slot = Slot::default();
        let g1 = slot.request(Some("u1"));
        slot.load_if_current(g1, "a", || Ok(())).unwrap();
        slot.request(Some("u2"));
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
