use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    time::Duration,
};

use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, PathBuilder, Pixels, SharedString, Size, Subscription, Task,
    WeakEntity, Window, canvas, div, img, point, prelude::*, px, rems, rgba, size, transparent_black, white,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _,
    button::Button,
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu as _,
    scroll::Scrollbar,
    tooltip::Tooltip,
    v_virtual_list, VirtualListScrollHandle,
};

use crate::{
    anilist::{self, AuthError, Change, ListEntry, Status},
    app::{Nagare, Screen, Shared},
    date,
    imdb,
    meta::{self, Anime, EpKey},
    nyaa::{self, Candidate},
    release,
    session::{Saved, Session, ask_seen},
    ui::{
        self, account, art,
        filters::format_label,
        icon, library, progress_bar, shape,
        shell::item,
        theme::{self, Paleta},
    },
};

const ROUNDED: &str = "Rounded Mplus 1c";
const LONG: u32 = 60;

/// A entrada da pessoa para este anime no AniList.
enum Account {
    Loading,
    SignedOut,
    Failed(SharedString),
    Ready(Option<ListEntry>),
}

#[derive(Debug, PartialEq)]
enum EpButton {
    Mark,
    MarkUpTo,
    Unmark,
}

/// Só o último visto desmarca: um clique errado num anterior apagaria vários.
fn ep_button(episode: u32, progress: u32) -> Option<EpButton> {
    if episode == progress {
        Some(EpButton::Unmark)
    } else if episode == progress + 1 {
        Some(EpButton::Mark)
    } else {
        (episode > progress).then_some(EpButton::MarkUpTo)
    }
}

pub(crate) fn resume(pos: f64, dur: f64) -> Option<(f32, u32)> {
    let ratio = pos / dur;
    (pos > 0. && dur > 0. && ratio < 0.85).then(|| (ratio as f32, ((dur - pos) / 60.).ceil() as u32))
}

fn card_count(a: &Anime, aired: u32, now: i64) -> u32 {
    a.next_airing.filter(|n| n.airing_at > now).map_or(aired, |n| aired.max(n.episode))
}

fn waiting<Tz: TimeZone>(a: &Anime, aired: u32, now: i64, year: i32, tz: &Tz) -> String {
    if a.upcoming {
        return "Ainda não estreou".into();
    }
    let next = a.next_airing.filter(|n| n.airing_at > now);
    match next.and_then(|n| Some((n.episode, date::date_time(n.airing_at, year, tz)?))) {
        Some((episode, when)) => format!("Você está em dia. O {episode} sai {when}"),
        None if aired > 0 => "Você viu tudo".into(),
        None => "Sem episódios ainda".into(),
    }
}

/// Uma linha da lista de episódios do player.
pub struct PanelEp {
    pub image: String,
    pub title: Option<String>,
    pub seen: bool,
    pub paused: Option<f32>,
    /// `Some` = ainda não saiu: quando sai.
    pub airs: Option<String>,
}

/// Nenhum grupo liberado tem o episódio: o usuário escolhe um dos outros, ou nada baixa.
struct Fora {
    episode: u32,
    others: Vec<Candidate>,
    other_seasons: Vec<Candidate>,
    selected: usize,
}

#[derive(Clone, Copy)]
struct Metrics {
    panel: f32,
    card: f32,
    columns: u32,
    count: u32,
    rem: f32,
    /// A maior nota do IMDb entre os episódios que já saíram.
    top: u8,
}

pub struct EpisodesView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    anime: Anime,
    titles: HashMap<u32, String>,
    keys: HashMap<u32, EpKey>,
    dates: HashMap<u32, String>,
    images: HashMap<u32, String>,
    mal_id: Option<i64>,
    positions: HashMap<u32, (f64, f64)>,
    /// O progresso daqui conta como assistido na tela, sem ir pro banco.
    account: Account,
    synopsis: Option<SharedString>,
    notes: Option<SharedString>,
    expanded: bool,
    spoilers: bool,
    score_input: Entity<InputState>,
    /// A geração da conta quando a entrada foi pedida: entrou ou saiu, pede de novo.
    generation: u64,
    fetch: Option<Task<()>>,
    scroll: VirtualListScrollHandle,
    /// Altura da ficha no último desenho: a lista virtual precisa dela antes de desenhar.
    ficha: Rc<Cell<f32>>,
    open_at: bool,
    /// A faixa da pergunta está neste desenho: a lista virtual precisa da altura antes.
    asked: bool,
    _subs: [Subscription; 4],
    /// O ani.zip respondeu sem nada, e o id do AniDB ainda não era conhecido.
    empty: bool,
    watched: HashSet<u32>,
    busy: Option<u32>,
    /// Episódio pedido antes de o ani.zip responder: a busca no Nyaa precisa da chave dele.
    pending: Option<u32>,
    /// Episódio que o player deixou quase todo visto: a página pergunta.
    ask: Option<u32>,
    fora: Option<Fora>,
    task: Option<Task<()>>,
}

impl EpisodesView {
    pub fn new(
        shared: Shared,
        root: WeakEntity<Nagare>,
        anime: Anime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = anime.id;
        let watched = shared.db.watched_episodes(anime.id).into_iter().collect();
        let positions = shared.db.positions(anime.id);
        let notes = shared.session.read(cx).data().and_then(|d| d.entries.iter().find(|e| e.anime.id == id)?.notes.clone());
        let score_input = cx.new(|cx| InputState::new(window, cx).placeholder("0 a 10"));
        let _subs = [
            cx.subscribe_in(&score_input, window, |this, _, ev, window, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => this.save_score(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }),
            cx.subscribe_in(&shared.session, window, |this, _: &Entity<Session>, saved: &Saved, window, cx| {
                if saved.media_id != this.anime.id {
                    return;
                }
                if this.ask.is_some_and(|n| saved.entry.is_some_and(|e| e.progress >= n)) {
                    this.ask = None;
                }
                match saved.entry {
                    Some(entry) => this.show_entry(Some(entry), window, cx),
                    None if saved.invalid => this.account = Account::SignedOut,
                    // O pedido pode ter chegado mesmo sem resposta, ou a entrada mudou em outro lugar.
                    None => this.load_entry(window, cx),
                }
                cx.notify();
            }),
            cx.observe_in(&shared.session, window, |this, session, window, cx| {
                if session.read(cx).generation != this.generation {
                    this.load_entry(window, cx);
                }
                cx.notify();
            }),
            cx.observe_in(&shared.imdb, window, |this, _, window, cx| {
                if this.empty && this.anidb(cx).is_some() {
                    this.load_episodes(window, cx);
                }
            }),
        ];
        let mut view = EpisodesView {
            shared,
            root,
            anime,
            titles: HashMap::new(),
            keys: HashMap::new(),
            dates: HashMap::new(),
            images: HashMap::new(),
            mal_id: None,
            positions,
            account: Account::Loading,
            synopsis: None,
            notes: notes.map(Into::into),
            expanded: false,
            spoilers: false,
            score_input,
            generation: 0,
            fetch: None,
            scroll: VirtualListScrollHandle::new(),
            ficha: Rc::default(),
            open_at: true,
            asked: false,
            _subs,
            empty: false,
            watched,
            busy: None,
            pending: None,
            ask: None,
            fora: None,
            task: None,
        };
        view.load_entry(window, cx);
        view.load_episodes(window, cx);
        view
    }

    fn anidb(&self, cx: &App) -> Option<u32> {
        self.shared.imdb.read(cx).data().anidb(self.anime.id)
    }

    fn load_episodes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.empty = false;
        let (http, id, anidb) = (self.shared.http.clone(), self.anime.id, self.anidb(cx));
        let fetched = self.shared.net(async move { meta::episode_data(&http, id, anidb).await });
        cx.spawn_in(window, async move |this, cx| {
            let data = fetched.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if data.is_empty() && anidb.is_none() {
                    // o mapa pode ter chegado enquanto o ani.zip respondia
                    if this.anidb(cx).is_some() {
                        return this.load_episodes(window, cx);
                    }
                    this.empty = true;
                }
                let page = imdb::Page {
                    id,
                    releasing: this.anime.status.as_deref() == Some("RELEASING"),
                    recent: imdb::recent(&data.dates, &data.keys, chrono::Utc::now().timestamp()),
                };
                let shared = this.shared.clone();
                shared.imdb.update(cx, |i, cx| i.visit(&shared, page, cx));
                this.titles = data.titles;
                this.keys = data.keys;
                this.images = data.images;
                this.mal_id = data.mal_id;
                this.dates = data.dates.into_iter().filter_map(|(n, d)| Some((n, date::air_date(&d, &Local)?))).collect();
                if let Some(episode) = this.pending.take() {
                    this.busy = None;
                    this.play(episode, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, id) = (self.shared.clone(), self.anime.id);
        self.generation = shared.session.read(cx).generation;
        let read = account::read_token(shared.demo, cx);
        match read {
            Some(_) => self.account = Account::Loading,
            None => {
                let entry = shared.session.read(cx).entry(id);
                self.show_entry(entry, window, cx);
            }
        }
        self.fetch = Some(cx.spawn_in(window, async move |this, cx| {
            let token = match read {
                Some(read) => read.await,
                None => {
                    // a demonstração guarda 2,5 s entre pedidos ao AniList
                    cx.background_executor().timer(Duration::from_millis(2500)).await;
                    Ok(None)
                }
            };
            let signed = matches!(token, Ok(Some(_)));
            let fetched = match token {
                Ok(token) => {
                    let http = shared.http.clone();
                    shared.net(async move { anilist::page(&http, token.as_ref(), id).await }).await
                }
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match fetched {
                    Ok(page) => {
                        if let Some(anime) = page.anime {
                            this.anime = anime;
                        }
                        this.synopsis = page.synopsis.map(Into::into);
                        if signed {
                            this.notes = page.notes.map(Into::into);
                            this.show_entry(page.entry, window, cx);
                        } else if !shared.demo {
                            this.account = Account::SignedOut;
                        }
                    }
                    Err(_) if shared.demo => {}
                    Err(AuthError::Invalid) => this.account = Account::SignedOut,
                    Err(AuthError::Other(msg)) => this.account = Account::Failed(msg.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_entry(&mut self, entry: Option<ListEntry>, window: &mut Window, cx: &mut Context<Self>) {
        let score = entry.and_then(|e| e.score).map(library::decimal).unwrap_or_default();
        self.score_input.update(cx, |i, cx| i.set_value(score, window, cx));
        self.account = Account::Ready(entry);
    }

    fn set_status(&mut self, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(entry) = self.account else { return };
        if entry.map(|e| e.status) != Some(status) {
            self.save(Change::Status(status), window, cx);
        }
    }

    fn save_score(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(Some(entry)) = self.account else { return };
        if self.shared.session.read(cx).saving {
            return;
        }
        let Some(score) = anilist::parse_score(&self.score_input.read(cx).value()) else {
            ui::toast("Digite uma nota de 0 a 10, com no máximo uma casa.", window, cx);
            return;
        };
        if score != anilist::raw_score(entry.score) {
            self.save(Change::Score(score), window, cx);
        }
    }

    fn click_episode(&mut self, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(entry) = self.account else { return };
        let change = match (ep_button(episode, entry.map_or(0, |e| e.progress)), entry) {
            (Some(EpButton::Unmark), Some(entry)) => anilist::unmark(entry),
            (Some(EpButton::Mark | EpButton::MarkUpTo), _) => anilist::mark(entry, episode, self.anime.episodes),
            _ => return,
        };
        self.save(change, window, cx);
    }

    /// Só chamar a partir de um clique (ou Enter) da pessoa: escreve na conta dela.
    fn save(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(before) = self.account else { return };
        let (shared, anime) = (self.shared.clone(), self.anime.clone());
        self.shared.session.update(cx, |s, cx| s.save(&shared, anime, before, change, window, cx));
    }

    pub fn refresh_watched(&mut self, cx: &mut Context<Self>) {
        self.watched = self.shared.db.watched_episodes(self.anime.id).into_iter().collect();
        self.positions = self.shared.db.positions(self.anime.id);
        cx.notify();
    }

    pub fn play_when_ready(&mut self, episode: u32, cx: &mut Context<Self>) {
        (self.busy, self.pending) = (Some(episode), Some(episode));
        cx.notify();
    }

    pub fn ask_about(&mut self, episode: u32, cx: &mut Context<Self>) {
        self.ask = Some(episode);
        cx.notify();
    }

    /// `None` = sem conta, `Some(None)` = fora da lista.
    pub fn known_entry(&self, cx: &App) -> Option<Option<ListEntry>> {
        match self.account {
            Account::Ready(entry) => Some(entry),
            Account::SignedOut => None,
            _ => {
                let session = self.shared.session.read(cx);
                session.data().is_some().then(|| session.entry(self.anime.id))
            }
        }
    }

    /// Quantos episódios a lista tem.
    pub fn count(&self, cx: &App) -> u32 {
        let now = chrono::Utc::now().timestamp();
        let progress = self.entry(cx).map_or(0, |e| e.progress);
        card_count(&self.anime, self.anime.aired(progress, now), now)
    }

    /// (vistos, total) para o topo do painel do player.
    pub fn seen_count(&self, cx: &App) -> (u32, u32) {
        let progress = self.entry(cx).map_or(0, |e| e.progress);
        let count = self.count(cx);
        let seen = (1..=count).filter(|&ep| self.seen(ep, progress)).count() as u32;
        (seen, self.anime.episodes.unwrap_or(count))
    }

    pub fn panel_ep(&self, ep: u32, cx: &App) -> PanelEp {
        let now = chrono::Utc::now().timestamp();
        let progress = self.entry(cx).map_or(0, |e| e.progress);
        let (image, title) = self.episode_art(ep);
        PanelEp {
            image: image.unwrap_or_default(),
            title,
            seen: self.seen(ep, progress),
            paused: self.paused(ep, progress).map(|(ratio, _)| ratio),
            airs: (ep > self.anime.aired(progress, now)).then(|| self.airs()),
        }
    }

    fn seen(&self, ep: u32, progress: u32) -> bool {
        ep <= progress || self.watched.contains(&ep)
    }

    /// Onde parou, só no próximo a ver.
    fn paused(&self, ep: u32, progress: u32) -> Option<(f32, u32)> {
        self.positions.get(&ep).and_then(|&(pos, dur)| resume(pos, dur)).filter(|_| ep == progress + 1)
    }

    fn airs(&self) -> String {
        self.anime
            .next_airing
            .and_then(|a| date::date_time(a.airing_at, chrono::Datelike::year(&Local::now()), &Local))
            .map_or("Sem data".to_string(), |when| format!("Sai {when}"))
    }

    pub fn busy(&self) -> Option<u32> {
        self.busy
    }

    /// Esperando a pessoa liberar um grupo.
    pub fn asks_release(&self) -> bool {
        self.fora.is_some()
    }

    pub fn cancel_search(&mut self, cx: &mut Context<Self>) {
        (self.task, self.busy, self.pending) = (None, None, None);
        cx.notify();
    }

    pub fn mal_id(&self) -> Option<i64> {
        self.mal_id
    }

    pub fn episode_art(&self, episode: u32) -> (Option<String>, Option<String>) {
        (self.images.get(&episode).cloned(), self.titles.get(&episode).cloned())
    }

    fn asking(&self, cx: &App) -> Option<u32> {
        self.ask.filter(|&n| !self.shared.session.read(cx).saving && ask_seen(self.known_entry(cx), n))
    }

    fn question(&self, episode: u32, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let text = format!("Você viu quase todo o episódio {episode}. Marcar como visto?");
        let mark = shape::primary("visto-sim", cx).label("Marcar como visto").on_click(cx.listener(move |this, _, window, cx| {
            let Some(entry) = this.known_entry(cx) else { return };
            let (shared, anime) = (this.shared.clone(), this.anime.clone());
            let change = anilist::mark(entry, episode, anime.episodes);
            this.shared.session.update(cx, |s, cx| s.save(&shared, anime, entry, change, window, cx));
        }));
        let no = shape::button("visto-nao", cx).label("Agora não").on_click(cx.listener(|this, _, _, cx| {
            this.ask = None;
            cx.notify();
        }));
        shape::surface(rems(1.25), p.cartao, p.contorno, None)
            .mt(rems(0.75))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(rems(0.5))
            .p(rems(0.75))
            .pl(rems(1.5))
            .child(div().relative().mr_auto().font_weight(FontWeight::SEMIBOLD).child(text))
            .child(div().relative().child(mark))
            .child(div().relative().child(no))
    }

    /// Busca o episódio no Nyaa e toca o melhor release liberado; sem liberado, abre o diálogo.
    pub fn play(&mut self, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.shared.demo {
            // só na demonstração, para fotografar o fim do episódio e a pergunta sem mpv, ou tocar um vídeo do disco
            return match std::env::var("NAGARE_DEMO_PLAY").as_deref() {
                Ok("fim") => self.open_player(episode, Vec::new(), Vec::new(), 0, false, window, cx),
                Ok("faixa") => self.ask_about(episode, cx),
                Ok(video) if std::path::Path::new(video).is_file() => {
                    let releases = [("Demo", 1080, 58, "1,4 GiB"), ("GrupoB", 720, 1, "700 MiB"), ("GrupoC", 1080, 0, "1,3 GiB")]
                        .map(|(group, height, seeders, size)| {
                            let title = format!("[{group}] {} - {episode:02} ({height}p)", self.anime.romaji);
                            let release = release::parse(&title);
                            let item = nyaa::Item { title, torrent_url: video.into(), seeders, size: size.into(), ..Default::default() };
                            Candidate { item, release }
                        });
                    self.open_player(episode, releases.into(), Vec::new(), 0, true, window, cx)
                }
                _ => ui::toast("Modo de demonstração: sem torrent.", window, cx),
            };
        }
        if self.busy == Some(episode) {
            return;
        }
        self.busy = Some(episode);
        self.fora = None;
        let (http, groups, queries) = (self.shared.http.clone(), self.shared.db.groups(), queries(&self.anime, episode));
        let ids = ids(&self.anime);
        let target = self.keys.get(&episode).copied();
        let picked = self.shared.net(async move {
            let (mut items, mut err) = (Vec::new(), None);
            let mut seen = HashSet::new();
            for q in queries {
                match nyaa::search(&http, &q).await {
                    Ok(found) => items.extend(found.into_iter().filter(|i| seen.insert(i.info_hash.clone()))),
                    Err(e) => err = Some(e),
                }
            }
            match err {
                Some(e) if items.is_empty() => Err(e),
                _ => {
                    let p = nyaa::pick(items, episode, &groups, &ids, target);
                    let auto = if p.allowed.is_empty() && !groups.is_empty() { nyaa::autoplay_fallback(&p.others, target, &ids, episode) } else { None };
                    anyhow::Ok((p, auto))
                }
            }
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match picked {
                    Err(_) => ui::toast("Não consegui falar com o Nyaa. Tenta de novo em instantes.", window, cx),
                    Ok((p, _)) if !p.allowed.is_empty() => {
                        let mut all = p.allowed;
                        all.extend(p.others);
                        this.open_player(episode, all, p.other_seasons, 0, true, window, cx);
                    }
                    Ok((mut p, Some(i))) => {
                        let melhor = p.others.remove(i);
                        p.others.insert(0, melhor);
                        this.open_player(episode, p.others, p.other_seasons, 0, true, window, cx);
                    }
                    Ok((p, _)) if p.others.is_empty() => {
                        ui::toast(format!("O Nyaa não tem o episódio {episode} ainda."), window, cx)
                    }
                    Ok((p, _)) => {
                        this.fora = Some(Fora { episode, others: p.others, other_seasons: p.other_seasons, selected: 0 });
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_player(
        &mut self,
        episode: u32,
        releases: Vec<Candidate>,
        other_seasons: Vec<Candidate>,
        idx: usize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (anime, target) = (self.anime.clone(), self.keys.get(&episode).copied());
        let page = cx.entity();
        let _ = self.root.update(cx, |root, cx| {
            // a pessoa pode ter saído desta página enquanto o Nyaa respondia
            let here = match root.history.current() {
                Screen::Episodes(e) => *e == page,
                Screen::Player(p) => p.read(cx).is_for(&page),
                _ => false,
            };
            if here {
                root.open_player(anime, episode, target, releases, other_seasons, idx, auto, window, cx);
            }
        });
    }

    fn baixar_mesmo_assim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.fora.take() {
            self.open_player(f.episode, f.others, f.other_seasons, f.selected, false, window, cx);
        }
    }

    fn liberar(&mut self, group: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = self.shared.db.groups();
        if !groups.iter().any(|g| g.eq_ignore_ascii_case(&group)) {
            groups.push(group);
        }
        let db = self.shared.db.clone();
        let saved = cx.background_executor().spawn(async move { db.set_groups(&groups) });
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(e) = saved {
                    ui::toast(format!("Não consegui salvar o grupo: {e}"), window, cx);
                }
                // O clique já liberou: toca mesmo se o banco falhou.
                this.baixar_mesmo_assim(window, cx);
            });
        })
        .detach();
    }
}

/// Buscas no Nyaa: romaji (como os grupos nomeiam), depois inglês, com o episódio em 2 dígitos e depois "batch".
fn queries(a: &Anime, episode: u32) -> Vec<String> {
    let titles: Vec<&String> = [Some(&a.romaji), a.english.as_ref()].into_iter().flatten().filter(|t| !t.is_empty()).collect();
    let mut q: Vec<String> = titles.iter().map(|t| format!("{t} {episode:02}")).collect();
    q.dedup();
    let mut batch: Vec<String> = titles.iter().map(|t| format!("{t} batch")).collect();
    batch.dedup();
    q.extend(batch);
    q
}

/// Identidade (título base, temporada) do anime pelos títulos romaji e inglês.
pub(crate) fn ids(a: &Anime) -> Vec<(String, u32)> {
    [Some(&a.romaji), a.english.as_ref()].into_iter().flatten().filter(|t| !t.is_empty()).map(|t| release::season_split(t)).collect()
}

/// Índices da lista na ordem de exibição: sem seeders no fim.
pub fn display_order(list: &[Candidate]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|&i| list[i].item.seeders == 0);
    order
}

pub(crate) fn badge(r: &release::Release) -> Option<String> {
    if r.special {
        return Some("OVA".into());
    }
    let season = r.season_ep.map(|e| e.0).or(r.season).or_else(|| r.seasons.first().copied().filter(|_| r.seasons.len() == 1));
    let part = r.part.map(|p| format!(" P{p}")).unwrap_or_default();
    match season {
        _ if r.seasons.len() > 1 => Some("PACOTE".into()),
        None if r.batch || r.implicit_pack => Some("PACOTE".into()),
        Some(n) => Some(format!("S{n}{part}")),
        None => None,
    }
}

/// Linha de release: grupo, selo de temporada, título, resolução, seeders, tamanho, selo de confiável.
pub fn release_row(c: &Candidate, selected: bool, cx: &App) -> gpui::Div {
    let t = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        .whitespace_nowrap()
        .when(selected, |d| d.bg(t.accent))
        .child(div().w(rems(8.5)).flex_shrink_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(c.release.group.clone().unwrap_or_else(|| "sem grupo".into())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .overflow_hidden()
                .children(badge(&c.release).map(|b| div().flex_shrink_0().text_xs().child(b)))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(t.muted_foreground).child(if c.release.batch { format!("{} (batch)", c.release.title) } else { c.release.title.clone() })),
        )
        .child(div().w(rems(3.5)).flex_shrink_0().child(c.release.resolution.map_or("?".into(), |r| format!("{r}p"))))
        .child(div().w(rems(6.75)).flex_shrink_0().child(format!("{} seeders", c.item.seeders)))
        .child(div().w(rems(4.5)).flex_shrink_0().child(c.item.size.clone()))
        .child(div().w(rems(4.75)).flex_shrink_0().text_color(t.success).child(if c.item.trusted { "Confiável" } else { "" }))
}

/// Triângulo cheio: o Lucide só traz o contorno.
pub(crate) fn play_triangle(side: f32, color: Hsla) -> Div {
    let paint = canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let at = |x: f32, y: f32| b.origin + point(b.size.width * x, b.size.height * y);
            let mut path = PathBuilder::fill();
            path.move_to(at(0.2, 0.08));
            path.line_to(at(0.92, 0.5));
            path.line_to(at(0.2, 0.92));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    div().flex_shrink_0().size(rems(side)).child(paint.size_full())
}

fn heading(text: &'static str) -> Div {
    div().mb_2().text_size(rems(0.875)).font_weight(FontWeight::SEMIBOLD).text_color(white().opacity(0.72)).child(text)
}

impl EpisodesView {
    fn entry(&self, cx: &App) -> Option<ListEntry> {
        match self.account {
            Account::Ready(entry) => entry,
            Account::SignedOut => None,
            _ => self.shared.session.read(cx).entry(self.anime.id),
        }
    }

    fn actions(&self, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let entry = self.entry(cx);
        let progress = entry.map_or(0, |e| e.progress);
        let aired = self.anime.aired(progress, now);
        let next = progress + 1;
        let row = div().flex().flex_wrap().items_center().gap_2().mt(rems(1.5));
        let tall = |b: Button| b.h(rems(2.75)).px(rems(1.375));
        let row = if next <= aired {
            let paused = self.positions.get(&next).is_some_and(|&(pos, dur)| resume(pos, dur).is_some());
            let label = if self.busy.is_some() {
                "Procurando...".to_string()
            } else {
                format!("{} episódio {next}", if paused { "Continuar" } else { "Assistir" })
            };
            let button = tall(shape::primary("assistir", cx)).child(play_triangle(0.875, p.escuro)).child(label);
            row.child(button.on_click(cx.listener(move |this, _, window, cx| {
                if this.busy.is_none() {
                    this.play(next, window, cx);
                }
            })))
        } else {
            let text = waiting(&self.anime, aired, now, chrono::Datelike::year(&Local::now()), &Local);
            row.child(div().mr(rems(0.75)).font_weight(FontWeight::SEMIBOLD).child(text))
        };
        let entry = match &self.account {
            Account::Loading | Account::SignedOut => return row,
            Account::Failed(msg) => {
                let retry = shape::ghost("entrada-tentar", cx).label("Tentar de novo");
                return row
                    .child(div().text_color(p.suave).child(msg.clone()))
                    .child(retry.on_click(cx.listener(|this, _, window, cx| this.load_entry(window, cx))));
            }
            Account::Ready(entry) => *entry,
        };
        let current = entry.map(|e| e.status);
        let saving = self.shared.session.read(cx).saving;
        let mut label = current.map_or("Adicionar à lista", Status::label).to_string();
        if let (Some(e), Some(total)) = (entry, self.anime.episodes)
            && e.progress > 0
        {
            label = format!("{label}, {} de {total}", e.progress);
        }
        let button = tall(shape::button("status", cx)).label(label).child(icon("chevron-down").size(rems(1.)));
        // O menu abre pelo invólucro mesmo com o botão desabilitado: enquanto salva, fica sem menu.
        let status = if saving {
            button.disabled(true).into_any_element()
        } else {
            let view = cx.weak_entity();
            button
                .dropdown_menu(move |menu, window, _| {
                    Status::ALL.into_iter().fold(library::menu_shape(menu, window), |menu, status| {
                        let view = view.clone();
                        menu.item(library::menu_item(status.label().into(), None).checked(current == Some(status)).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.set_status(status, window, cx));
                        }))
                    })
                })
                .into_any_element()
        };
        row.child(status).when_some(entry, |row, e| {
            let typed = anilist::parse_score(&self.score_input.read(cx).value());
            let changed = typed != Some(anilist::raw_score(e.score));
            row.child(
                div()
                    .h(rems(2.75))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(rems(1.25))
                    .pr(rems(0.5))
                    .rounded(px(999.))
                    .bg(white().opacity(0.1))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Sua nota")
                    .child(div().w(rems(4.)).font_weight(FontWeight::BOLD).child(Input::new(&self.score_input).appearance(false).text_size(rems(1.)).disabled(saving))),
            )
            .when(changed, |row| {
                row.child(
                    tall(shape::ghost("salvar-nota", cx))
                        .label("Salvar nota")
                        .disabled(saving)
                        .on_click(cx.listener(|this, _, window, cx| this.save_score(window, cx))),
                )
            })
        })
    }

    fn info(&self, title_size: f32, cx: &mut Context<Self>) -> Div {
        let a = &self.anime;
        let mut facts = Vec::new();
        if let Some(format) = a.format.as_deref().map(format_label) {
            facts.push(a.start.and_then(|d| d.year).map_or(format.to_string(), |y| format!("{format} de {y}")));
        }
        if let Some(total) = a.episodes {
            let noun = if total > 1 { "episódios" } else { "episódio" };
            let each = a.duration.map(|m| format!(" de {m} min")).unwrap_or_default();
            facts.push(format!("{total} {noun}{each}"));
        }
        facts.extend(a.studio.clone());
        let rating = self.shared.imdb.read(cx).data().show(a.id);
        let synopsis = self.synopsis.clone().map(|text| {
            let shown: SharedString = if self.expanded { text } else { text.replace('\n', " ").into() };
            item("sinopse", rems(0.5), cx)
                .max_w(rems(46.))
                .line_height(rems(1.5))
                .text_color(white().opacity(0.85))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.expanded = !this.expanded;
                    cx.notify();
                }))
                .child(div().when(!self.expanded, |d| d.line_clamp(4).text_ellipsis()).child(shown))
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .font_family(ROUNDED)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_size(rems(title_size))
                    .line_height(rems(title_size * 1.15))
                    .child(a.title.clone()),
            )
            .when(a.title != a.romaji, |d| d.child(div().mt_1().text_color(white().opacity(0.72)).child(a.romaji.clone())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(rems(1.25))
                    .gap_y_1()
                    .my(rems(0.875))
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(rating.map(|r| shape::imdb("imdb", r, " no IMDb")))
                    .children(facts.into_iter().map(|f| div().child(f))),
            )
            .children(synopsis)
            .child(self.actions(cx))
    }

    fn comment(&self) -> Option<Div> {
        let notes = self.notes.clone()?;
        Some(div().child(heading("Seu comentário")).child(div().font_weight(FontWeight::SEMIBOLD).line_height(rems(1.45)).child(notes)))
    }

    fn tags(&self, cx: &mut Context<Self>) -> Option<Div> {
        let a = &self.anime;
        let genres = a.genres.iter().map(|g| (g.clone(), true));
        let open = a.tags.iter().filter(|t| !t.spoiler).take(7).map(|t| (t.name.clone(), false));
        let spoilers: Vec<String> = a.tags.iter().filter(|t| t.spoiler).map(|t| t.name.clone()).collect();
        let hidden = spoilers.len();
        let shown = spoilers.into_iter().filter(|_| self.spoilers).map(|name| (name, false));
        let all: Vec<(String, bool)> = genres.chain(open).chain(shown).collect();
        if all.is_empty() && hidden == 0 {
            return None;
        }
        let tag = |index: usize, filled: bool| {
            item(("tag", index), rems(99.), cx)
                .min_h(rems(2.25))
                .px(rems(0.875))
                .flex()
                .items_center()
                .border_1()
                .text_size(rems(0.9375))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|d| d.bg(white().opacity(0.2)))
                .map(|d| {
                    if filled {
                        d.bg(white().opacity(0.1))
                    } else {
                        d.border_color(white().opacity(0.2)).text_color(white().opacity(0.85))
                    }
                })
        };
        let mut chips: Vec<AnyElement> = all
            .into_iter()
            .enumerate()
            .map(|(i, (name, filled))| {
                let genre = name.clone();
                tag(i, filled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let genre = genre.clone();
                        let _ = this.root.update(cx, |root, cx| root.open_library_genre(genre, window, cx));
                    }))
                    .child(name)
                    .into_any_element()
            })
            .collect();
        if hidden > 0 && !self.spoilers {
            let reveal = tag(usize::MAX, false).on_click(cx.listener(|this, _, _, cx| {
                this.spoilers = true;
                cx.notify();
            }));
            chips.push(reveal.child(format!("Mostrar {hidden} com spoiler")).into_any_element());
        }
        Some(div().child(heading("Gêneros e tags")).child(div().flex().flex_wrap().gap(rems(0.375)).children(chips)))
    }

    fn render_ficha(&mut self, m: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let width_rem = m.panel / m.rem;
        let (cover, title, gap) = match width_rem {
            w if w > 100. => (14., 2.25, 2.),
            w if w > 84. => (13., 2.25, 2.),
            _ => (11., 1.875, 1.5),
        };
        let height = self.ficha.get();
        let backdrop = (height > 0.).then(|| {
            let request = art::Request {
                url: self.anime.cover_medium.clone(),
                kind: art::Kind::Backdrop(art::Blur::backdrop(p.prefs.fundo)),
                width: m.panel - 3. * m.rem,
                height,
                radius: 1.25 * m.rem,
            };
            self.shared.art.update(cx, |art, cx| art.get(request, window, cx))
        });
        let (measured, view) = (self.ficha.clone(), cx.weak_entity());
        let measure = canvas(
            move |bounds, _, cx| {
                let now = f32::from(bounds.size.height);
                if (measured.get() - now).abs() > 0.5 {
                    measured.set(now);
                    cx.defer(move |cx| drop(view.update(cx, |_, cx| cx.notify())));
                }
            },
            |_, _, _, _| {},
        );
        let color = theme::tinta(self.anime.color.as_deref());
        let picture = art::picture(&self.shared.art, &self.anime.cover, color, rems(cover), rems(cover / 0.7), rems(0.875), window, cx);
        let top = div().flex().items_start().gap(rems(gap)).child(picture).child(self.info(title, cx).self_center());
        let (comment, tags) = (self.comment(), self.tags(cx));
        let content = if width_rem > 100. {
            let aside = (comment.is_some() || tags.is_some())
                .then(|| div().w(rems(24.)).flex_shrink_0().self_center().flex().flex_col().gap(rems(1.25)).children(comment).children(tags));
            top.children(aside)
        } else {
            let aside = (comment.is_some() || tags.is_some()).then(|| {
                div()
                    .flex()
                    .items_start()
                    .gap(rems(2.5))
                    .children(comment.map(|c| c.flex_shrink_0().max_w(rems(24.))))
                    .children(tags.map(|t| t.flex_1().min_w_0()))
            });
            div().flex().flex_col().gap(rems(gap)).child(top).children(aside)
        };
        let card = div()
            .relative()
            .child(shape::surface(rems(1.25), p.cartao, transparent_black(), None).absolute().inset_0())
            .children(backdrop.flatten().map(|image| img(image).absolute().inset_0().size_full()))
            .child(shape::surface(rems(1.25), transparent_black(), p.contorno, None).absolute().inset_0())
            .child(measure.absolute().inset_0().size_full())
            .child(content.relative().p(rems(1.5)));
        div().w_full().flex().flex_col().pt(rems(1.5)).px(rems(1.5)).child(card)
    }

    fn episode(&self, ep: u32, m: Metrics, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let progress = self.entry(cx).map_or(0, |e| e.progress);
        let width = m.card / m.rem;
        let (w, h) = (rems(width), rems(width * 9. / 16.));
        let color = theme::tinta(self.anime.color.as_deref());
        let light = theme::luz(self.anime.color.as_deref());
        let number = div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_color(light);
        let small = |text: String| div().text_size(rems(0.875)).line_height(rems(1.225)).text_color(p.suave).child(text);
        let title = |text: String| div().line_clamp(2).text_ellipsis().line_height(rems(1.25)).font_weight(FontWeight::SEMIBOLD).child(text);

        if ep > self.anime.aired(progress, now) {
            let when = self.airs();
            return div()
                .flex_shrink_0()
                .w(w)
                .child(
                    shape::surface(rems(0.875), color, transparent_black(), None)
                        .w(w)
                        .h(h)
                        .opacity(0.6)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(icon("clock").size(rems(1.5)).text_color(light))
                        .child(number.relative().text_size(rems(2.25)).child(ep.to_string())),
                )
                .child(div().mt_2().child(title(when)))
                .into_any_element();
        }

        let rating = self.keys.get(&ep).and_then(|&k| self.shared.imdb.read(cx).data().episode(self.anime.id, k)).map(|r| {
            let color = if r.tenths >= m.top { p.texto } else { p.suave };
            shape::imdb(("imdb", ep as u64), r, "").line_height(rems(1.25)).text_color(color)
        });
        let seen = self.seen(ep, progress);
        let current = ep == progress + 1;
        let paused = self.paused(ep, progress);
        let focus = window.use_keyed_state(("ep", ep as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
        let within = focus.contains_focused(window, cx);
        let ring = focus.is_focused(window) && window.last_input_was_keyboard();

        let url = self.images.get(&ep).cloned().unwrap_or_default();
        let picture = art::picture(&self.shared.art, &url, if seen { p.moldura } else { color }, w, h, rems(0.875), window, cx);
        let known = matches!(self.account, Account::Ready(_));
        let action = known.then(|| ep_button(ep, progress)).flatten().map(|kind| match kind {
            EpButton::Mark => "Marcar como visto".to_string(),
            EpButton::MarkUpTo => format!("Marcar do {} ao {ep} como vistos", progress + 1),
            EpButton::Unmark => "Desmarcar".to_string(),
        });
        let mark = (action.is_some() || seen).then(|| {
            let saving = self.shared.session.read(cx).saving;
            let clickable = action.is_some();
            let tip: SharedString = action.map_or("Visto".into(), Into::into);
            div()
                .id(("marcar", ep))
                .absolute()
                .top(rems(0.5))
                .right(rems(0.5))
                .size(rems(2.25))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(transparent_black())
                .bg(p.escuro.opacity(0.82))
                .text_color(if seen { light } else { white() })
                .opacity(if seen || current || within { 1. } else { 0. })
                .group_hover("ep", |d| d.opacity(1.))
                .focus_visible(|d| d.opacity(1.).border_color(p.texto))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(clickable, |d| {
                    d.tab_index(0).cursor_pointer().hover(|d| d.bg(p.texto).text_color(p.escuro)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            if !saving {
                                this.click_episode(ep, window, cx);
                            }
                        },
                    ))
                })
                .child(icon("check").size(rems(1.125)))
        });
        let frame = div()
            .relative()
            .w(w)
            .h(h)
            .when(seen, |d| d.child(shape::surface(rems(0.875), p.moldura, transparent_black(), None).absolute().inset_0()))
            .child(picture.when(seen, |d| d.relative().opacity(0.5)))
            .when(url.is_empty(), |d| {
                d.child(div().absolute().inset_0().flex().items_center().justify_center().child(number.text_size(rems(2.25)).child(ep.to_string())))
            })
            .when(!url.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(rems(0.5))
                        .bottom(rems(0.5))
                        .min_w(rems(2.))
                        .px_2()
                        .py_1()
                        .flex()
                        .justify_center()
                        .rounded(rems(0.375))
                        .bg(p.escuro.opacity(0.85))
                        .font_family(ROUNDED)
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .line_height(rems(1.2))
                        .child(ep.to_string()),
                )
            })
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    div()
                        .size(rems(3.25))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.texto)
                        .opacity(if ring { 1. } else { 0. })
                        .group_hover("ep", |d| d.opacity(1.))
                        .child(play_triangle(1.25, p.escuro)),
                ),
            )
            .children(paused.map(|(ratio, _)| {
                div().absolute().left(rems(3.25)).right(rems(0.625)).bottom(rems(0.625)).child(progress_bar(ratio, light))
            }))
            .when(ring, |d| d.child(div().absolute().inset(px(-4.)).border_2().border_color(p.texto).rounded(rems(1.33))))
            .children(mark);
        let under = if self.busy == Some(ep) {
            "Procurando...".to_string()
        } else if let Some((_, left)) = paused {
            format!("Faltam {left} min")
        } else {
            self.dates.get(&ep).cloned().unwrap_or_default()
        };
        div()
            .id(("ep", ep))
            .group("ep")
            .track_focus(&focus)
            .flex_shrink_0()
            .w(w)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.busy.is_none() {
                    this.play(ep, window, cx);
                }
            }))
            .child(frame)
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_start()
                    .gap(rems(0.75))
                    .child(title(self.titles.get(&ep).cloned().unwrap_or_else(|| format!("Episódio {ep}"))).flex_1().min_w_0())
                    .children(rating),
            )
            .child(small(under).mt(rems(0.125)))
            .into_any_element()
    }

    fn row_height(&self, row: usize, rows: usize, m: Metrics) -> f32 {
        match row {
            0 if self.ficha.get() > 0. => self.ficha.get() + 1.5 * m.rem,
            0 => 23.5 * m.rem,
            r if r == rows - 1 => 2.5 * m.rem,
            1 if self.asked => 10.25 * m.rem,
            1 => 5.5 * m.rem,
            _ => m.card * 9. / 16. + 6.1 * m.rem,
        }
    }

    fn render_rows(&mut self, range: Range<usize>, rows: usize, m: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .map(|row| {
                let height = px(self.row_height(row, rows, m));
                match row {
                    0 => self.render_ficha(m, window, cx).h(height).into_any_element(),
                    r if r == rows - 1 => div().w_full().h(height).into_any_element(),
                    1 => {
                        let p = Paleta::get(cx);
                        let question = self.asking(cx).map(|n| self.question(n, cx));
                        let now = chrono::Utc::now().timestamp();
                        let entry = self.entry(cx);
                        let progress = entry.map_or(0, |e| e.progress);
                        let behind = self.anime.aired(progress, now).saturating_sub(progress);
                        div()
                            .w_full()
                            .h(height)
                            .px(rems(1.5))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .pb(rems(0.75))
                            .child(div().children(question))
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap_3()
                                    .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.25)).child("Episódios"))
                                    .when(entry.is_some() && behind > 1, |d| {
                                        d.child(div().text_size(rems(0.875)).text_color(p.suave).child(format!("{behind} para ver")))
                                    }),
                            )
                            .into_any_element()
                    }
                    r => {
                        let first = (r as u32 - 2) * m.columns + 1;
                        let last = (first + m.columns - 1).min(m.count);
                        let cards: Vec<_> = (first..=last).map(|ep| self.episode(ep, m, window, cx)).collect();
                        div().w_full().h(height).px(rems(1.5)).flex().items_start().gap(rems(1.)).children(cards).into_any_element()
                    }
                }
            })
            .collect()
    }

    fn render_fora(&self, f: &Fora, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Paleta::get(cx);
        let group = f.others[f.selected].release.group.clone();
        let rows: Vec<_> = display_order(&f.others)
            .into_iter()
            .map(|i| {
                div()
                    .id(("fora", i))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.fora.as_mut() {
                            f.selected = i;
                        }
                        cx.notify();
                    }))
                    .child(release_row(&f.others[i], i == f.selected, cx))
            })
            .collect();
        let seasons = (!f.other_seasons.is_empty()).then(|| {
            shape::ghost("outras-temporadas", cx).label(format!("Mostrar outras temporadas ({})", f.other_seasons.len())).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(f) = this.fora.as_mut() {
                        let outras = std::mem::take(&mut f.other_seasons);
                        f.others.extend(outras);
                    }
                    cx.notify();
                }),
            )
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000b3))
            // o fundo bloqueia o mouse: sem isso o clique no diálogo também cai no cartão de episódio embaixo
            .occlude()
            .child(
                shape::surface(rems(1.25), p.cartao, p.contorno, None)
                    .w(rems(48.))
                    .max_w_full()
                    .max_h(rems(32.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p(rems(1.5))
                    .child(
                        div()
                            .relative()
                            .font_family(ROUNDED)
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .text_size(rems(1.25))
                            .child("Nenhum grupo liberado tem esse episódio"),
                    )
                    .child(div().id("fora-lista").relative().flex_1().min_h_0().overflow_y_scroll().children(rows).children(seasons))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(shape::ghost("cancelar", cx).label("Cancelar").on_click(cx.listener(|this, _, _, cx| {
                                this.fora = None;
                                cx.notify();
                            })))
                            .children(group.map(|g| {
                                shape::button("liberar", cx)
                                    .label(format!("Liberar {g}"))
                                    .on_click(cx.listener(move |this, _, window, cx| this.liberar(g.clone(), window, cx)))
                            }))
                            .child(
                                shape::primary("baixar", cx)
                                    .label("Baixar mesmo assim")
                                    .on_click(cx.listener(|this, _, window, cx| this.baixar_mesmo_assim(window, cx))),
                            ),
                    ),
            )
    }
}

impl Render for EpisodesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now().timestamp();
        let progress = self.entry(cx).map_or(0, |e| e.progress);
        let aired = self.anime.aired(progress, now);
        let count = card_count(&self.anime, aired, now);
        // shortcut: percorre a série inteira a cada desenho, guardar o valor se um anime de mil episódios engasgar
        let data = self.shared.imdb.read(cx).data();
        let top = (1..=aired).filter_map(|n| data.episode(self.anime.id, *self.keys.get(&n)?)).map(|r| r.tenths).max().unwrap_or(0);
        let rem = f32::from(window.rem_size());
        let panel = f32::from(ui::panel_width(window));
        let (columns, card) = library::grid(panel - 3. * rem, 17. * rem, rem);
        let m = Metrics { panel, card, columns: columns as u32, count, rem, top };
        let rows = if count == 0 { 2 } else { count.div_ceil(m.columns) as usize + 3 };
        self.asked = self.asking(cx).is_some();
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new((0..rows).map(|r| size(px(panel), px(self.row_height(r, rows, m)))).collect());
        if self.open_at && self.ficha.get() > 0. && !matches!(self.account, Account::Loading) {
            self.open_at = false;
            let row = progress.min(count.saturating_sub(1)) / m.columns;
            if count > LONG && row > 0 {
                self.scroll.scroll_to_item(2 + row as usize, gpui::ScrollStrategy::Center);
                cx.notify();
            }
        }
        let list = v_virtual_list(cx.entity(), "episodios", sizes, move |this, range, window, cx| {
            this.render_rows(range, rows, m, window, cx)
        })
        .with_item_to_measure_index(rows - 1)
        .track_scroll(&self.scroll);
        let dialog = self.fora.as_ref().map(|f| self.render_fora(f, cx).into_any_element());
        div().size_full().relative().child(list).child(Scrollbar::vertical(&self.scroll)).children(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anime(romaji: &str, english: Option<&str>) -> Anime {
        Anime { id: 1, romaji: romaji.into(), english: english.map(Into::into), ..Default::default() }
    }

    #[test]
    fn busca_romaji_depois_ingles_com_dois_digitos() {
        let a = anime("Sample Show", Some("Sample Show: English"));
        assert_eq!(
            queries(&a, 5),
            ["Sample Show 05", "Sample Show: English 05", "Sample Show batch", "Sample Show: English batch"]
        );
        assert_eq!(queries(&a, 112)[..2], ["Sample Show 112", "Sample Show: English 112"]);
        assert_eq!(queries(&anime("", Some("Only English")), 1), ["Only English 01", "Only English batch"]);
        assert_eq!(queries(&anime("Same", Some("Same")), 1), ["Same 01", "Same batch"]);
    }

    #[test]
    fn botao_de_cada_episodio() {
        let buttons = |progress| (1..=5).map(|ep| ep_button(ep, progress)).collect::<Vec<_>>();
        use EpButton::*;
        assert_eq!(buttons(0), [Some(Mark), Some(MarkUpTo), Some(MarkUpTo), Some(MarkUpTo), Some(MarkUpTo)]);
        assert_eq!(buttons(3), [None, None, Some(Unmark), Some(Mark), Some(MarkUpTo)]);
        assert_eq!(buttons(5), [None, None, None, None, Some(Unmark)]);
    }

    #[test]
    fn onde_parou_cartoes_e_espera() {
        assert_eq!(resume(600., 1440.), Some((600. / 1440., 14)));
        assert_eq!(resume(1300., 1440.), None);
        assert_eq!((resume(0., 1440.), resume(5., 0.)), (None, None));
        let utc = chrono::Utc;
        let mut a = Anime { episodes: Some(12), next_airing: Some(crate::meta::Airing { episode: 8, airing_at: 86_400 }), ..Default::default() };
        assert_eq!(card_count(&a, 7, 0), 8);
        assert_eq!(card_count(&a, 8, 90_000), 8);
        assert_eq!(waiting(&a, 7, 0, 1970, &utc), "Você está em dia. O 8 sai sex, 02/01 às 00:00");
        a.next_airing = None;
        assert_eq!((card_count(&a, 12, 0), waiting(&a, 12, 0, 1970, &utc)), (12, "Você viu tudo".into()));
        assert_eq!(waiting(&a, 0, 0, 1970, &utc), "Sem episódios ainda");
        a.upcoming = true;
        assert_eq!(waiting(&a, 0, 0, 1970, &utc), "Ainda não estreou");
    }

    #[test]
    fn identidade_do_anime() {
        let a = anime("Demo:Test kara Sample Story", Some("Demo:TEST -Sample Life-"));
        assert_eq!(ids(&a).len(), 2);
        assert_eq!(ids(&a)[0], release::season_split("Demo Test kara Sample Story"));
        let u = ids(&anime("Example Remake (2022)", None));
        assert_eq!(u[0], release::season_split(&release::parse("[GroupA] Example Remake (2022) - 05 (1080p)").title));
    }
}
