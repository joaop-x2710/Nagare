//! Estado do app e a ponte entre a thread do GPUI e o que bloqueia ou precisa de tokio.
use std::{
    future::Future,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui::{
    Context, DispatchPhase, Entity, KeystrokeEvent, MouseButton, MouseDownEvent, NavigationDirection, Subscription, Window,
    WindowBackgroundAppearance, canvas, div, prelude::*, rems,
};
use gpui_component::Theme;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

use crate::{
    cache,
    db::Db,
    imdb::Imdb,
    meta::{Anime, EpKey},
    anilist::Status,
    nyaa::Candidate,
    player::{Player, host::Host, quality},
    session::Session,
    setup,
    torrent::Engine,
    ui::{
        self,
        art::Art,
        episodes::EpisodesView,
        groups::GroupsView,
        home::HomeView,
        library::LibraryView,
        player_view::PlayerView,
        search::{self, SearchView},
        settings::SettingsView,
        shape,
        shell::History,
        theme::{self, Paleta},
    },
};

/// O que todas as telas usam. Barato de clonar.
#[derive(Clone)]
pub struct Shared {
    pub http: reqwest::Client,
    rt: Arc<tokio::runtime::Runtime>,
    pub db: Arc<Db>,
    /// Sobe em segundo plano ao abrir o app; vazio até lá.
    pub engine: Arc<OnceLock<Engine>>,
    pub player: Arc<Player>,
    pub dir: PathBuf,
    pub demo: bool,
    pub session: Entity<Session>,
    pub art: Entity<Art>,
    pub imdb: Entity<Imdb>,
    last_request: Arc<tokio::sync::Mutex<Option<Instant>>>,
}

impl Shared {
    /// Roda um future do reqwest no tokio do app: o executor do GPUI não tem reactor.
    pub fn net<T, F>(&self, f: F) -> impl Future<Output = T> + use<T, F>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let task = self.rt.spawn(f);
        async move { task.await.expect("tarefa de rede caiu") }
    }

    /// `net` para pedido público ao AniList: a demonstração guarda 2,5 s entre um e outro.
    pub fn paced<T, F>(&self, f: F) -> impl Future<Output = T> + use<T, F>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (last, demo) = (self.last_request.clone(), self.demo);
        self.net(async move {
            if demo {
                let mut last = last.lock().await;
                if let Some(at) = *last {
                    tokio::time::sleep_until((at + Duration::from_millis(2500)).into()).await;
                }
                *last = Some(Instant::now());
            }
            f.await
        })
    }
}

pub fn demo_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("NAGARE_DEMO").filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// `%LOCALAPPDATA%\Nagare`
pub fn data_dir() -> PathBuf {
    if let Some(demo) = demo_dir() {
        return demo;
    }
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("Nagare")
}

/// `<pasta do exe>\mpv\mpv.exe`; em debug cai no `mpv\` da raiz do repositório; senão `data_dir()\mpv\mpv.exe` (baixado na primeira abertura).
fn mpv_exe() -> PathBuf {
    let exe = std::env::current_exe().expect("caminho do exe");
    let path = exe.with_file_name("mpv").join("mpv.exe");
    if path.exists() {
        return path;
    }
    if cfg!(debug_assertions) {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("mpv").join("mpv.exe");
        if dev.exists() {
            return dev;
        }
    }
    data_dir().join("mpv").join("mpv.exe")
}

#[derive(Clone)]
pub enum Screen {
    Home,
    Library(Entity<LibraryView>),
    Episodes(Entity<EpisodesView>),
    Player(Entity<PlayerView>),
    Groups(Entity<GroupsView>),
    Settings(Entity<SettingsView>),
}

pub struct Nagare {
    pub(crate) shared: Shared,
    home: Entity<HomeView>,
    search: Entity<SearchView>,
    opening_search: bool,
    pub(crate) history: History<Screen>,
    pub(crate) nav: u64,
    host: Rc<Host>,
    gpui_hwnd: isize,
    /// A pessoa entrou em tela cheia com o player aberto: o Voltar dele sai.
    player_fullscreen: bool,
    _subs: [Subscription; 6],
}

impl Nagare {
    pub fn new(db: Arc<Db>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dir, demo) = (data_dir(), demo_dir().is_some());
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().expect("cliente HTTP");
        let rt = Arc::new(tokio::runtime::Runtime::new().expect("runtime tokio"));
        let art = cx.new(|_| Art::new(http.clone(), rt.clone(), &dir));
        let session = cx.new(|_| Session::new());
        let imdb = cx.new(|_| Imdb::default());
        let RawWindowHandle::Win32(h) = window.window_handle().expect("HWND da janela").as_raw() else {
            unreachable!("só Windows")
        };
        let host = Rc::new(Host::new(HWND(h.hwnd.get() as *mut _)).expect("janela do vídeo"));
        let player = Arc::new(Player::new(mpv_exe(), host.hwnd().0 as isize, &dir));
        let shared = Shared { http, rt, db, engine: Arc::default(), player, dir: dir.clone(), demo, session, art, imdb, last_request: Arc::default() };
        if !demo {
            start_backend(shared.clone(), dir, window, cx);
        }
        shared.session.update(cx, |s, cx| s.open(&shared, window, cx));
        shared.art.update(cx, |a, cx| a.sweep_disk(cx));
        shared.imdb.update(cx, |i, cx| i.open(&shared, cx));
        let root = cx.weak_entity();
        let home = cx.new(|cx| HomeView::new(shared.clone(), root.clone(), cx));
        home.update(cx, |h, cx| h.visit(cx));
        let search = cx.new(|cx| SearchView::new(shared.clone(), root, home.clone(), window, cx));
        let _subs = [
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&shared.session, |_, _, cx| cx.notify()),
            cx.observe(&shared.art, |_, _, cx| cx.notify()),
            cx.observe(&shared.imdb, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |_, window, cx| fit_text(window, cx)),
            // o ouvinte de tecla de um elemento só dispara com o foco dentro dele
            cx.observe_keystrokes(|this, e, window, cx| this.shortcut(e, window, cx)),
        ];
        fit_text(window, cx);
        Nagare {
            home,
            search,
            opening_search: false,
            shared,
            history: History::new(Screen::Home),
            nav: 0,
            host,
            gpui_hwnd: h.hwnd.get(),
            player_fullscreen: false,
            _subs,
        }
    }

    fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.dismiss(cx));
        self.history.go(screen);
        self.nav += 1;
        cx.notify();
    }

    fn refresh_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.history.current(), Screen::Home | Screen::Library(_)) {
            let shared = self.shared.clone();
            self.shared.session.update(cx, |s, cx| s.refresh_if_stale(&shared, window, cx));
        }
        if matches!(self.history.current(), Screen::Home) {
            self.home.update(cx, |h, cx| h.visit(cx));
        }
    }

    pub fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.history.current(), Screen::Home) {
            self.go(Screen::Home, cx);
            self.refresh_list(window, cx);
        }
    }

    /// A busca abre por cima da tela em que a pessoa está, menos o player.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).open {
            self.search.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.open_search_for(String::new(), window, cx);
        }
    }

    pub fn open_search_for(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening_search || self.player().is_some() {
            return;
        }
        self.opening_search = true;
        let hwnd = self.gpui_hwnd;
        cx.spawn_in(window, async move |this, cx| {
            // fora do `update`: o PrintWindow manda mensagens para a própria janela
            let shot = search::window_photo(hwnd);
            let _ = this.update_in(cx, |this, window, cx| {
                this.opening_search = false;
                if this.player().is_none() {
                    this.nav += 1;
                    this.search.update(cx, |s, cx| s.show(shot, query, window, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_library(&mut self, status: Option<Status>, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.history.current(), Screen::Library(l) if l.read(cx).status() == status) {
            self.show_library(status, None, window, cx);
        }
    }

    pub fn open_library_genre(&mut self, genre: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_library(None, Some(genre), window, cx);
    }

    fn show_library(&mut self, status: Option<Status>, genre: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        let view = cx.new(|cx| LibraryView::new(shared, root, status, genre, window, cx));
        self.go(Screen::Library(view), cx);
        self.refresh_list(window, cx);
    }

    pub fn open_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.history.current(), Screen::Groups(_)) {
            let shared = self.shared.clone();
            let view = cx.new(|cx| GroupsView::new(shared, window, cx));
            self.go(Screen::Groups(view), cx);
        }
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.history.current(), Screen::Settings(_)) {
            let shared = self.shared.clone();
            let view = cx.new(|cx| SettingsView::new(shared, window, cx));
            self.go(Screen::Settings(view), cx);
        }
    }

    pub fn open_episodes(&mut self, anime: Anime, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        let view = cx.new(|cx| EpisodesView::new(shared, root, anime, window, cx));
        self.go(Screen::Episodes(view), cx);
    }

    pub fn watch(&mut self, anime: Anime, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.open_episodes(anime, window, cx);
        if let Screen::Episodes(e) = self.history.current() {
            e.update(cx, |e, cx| e.play_when_ready(episode, cx));
        }
    }

    fn shortcut(&mut self, e: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = e.keystroke.modifiers;
        // o "?" chega como Shift + "/" em alguns teclados
        let key = if e.keystroke.key_char.as_deref() == Some("?") { "?" } else { e.keystroke.key.as_str() };
        // o Tab é uma ação do kit: a barra escondida tem que voltar para o foco ter onde parar
        if key == "tab"
            && let Some(player) = self.player()
        {
            return player.update(cx, |p, cx| p.poke(cx));
        }
        // alguém já usou a tecla: o Esc que fecha um menu não sai da tela cheia
        if e.action.is_some() {
            return;
        }
        if !(mods.control || mods.alt || mods.platform)
            && let Some(player) = self.player()
            && player.update(cx, |p, cx| p.key(key, window, cx))
        {
            return cx.stop_propagation();
        }
        let fullscreen = window.is_fullscreen();
        match key {
            "left" if mods.alt => self.back(window, cx),
            "k" if mods.control && self.player().is_none() => self.open_search(window, cx),
            "f11" => self.set_fullscreen(!fullscreen, window, cx),
            "escape" if fullscreen => self.set_fullscreen(false, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn set_fullscreen(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.player_fullscreen = on && self.player().is_some();
        if window.is_fullscreen() != on {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    pub(crate) fn leave_player_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player_fullscreen {
            self.set_fullscreen(false, window, cx);
        }
    }

    fn player(&self) -> Option<Entity<PlayerView>> {
        match self.history.current() {
            Screen::Player(p) => Some(p.clone()),
            _ => None,
        }
    }

    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).open {
            return self.search.update(cx, |s, cx| s.close(window, cx));
        }
        // o player tem o próprio "Voltar" (para o mpv e salva o progresso), que acaba no `close_player`
        if let Some(player) = self.player() {
            window.defer(cx, move |window, cx| player.update(cx, |p, cx| p.back(window, cx)));
        } else if self.history.back() {
            self.nav += 1;
            self.refresh_list(window, cx);
            cx.notify();
        }
    }

    pub fn close_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player().is_none() || !self.history.back() {
            return;
        }
        if let Screen::Episodes(e) = self.history.current() {
            e.update(cx, |e, cx| e.refresh_watched(cx));
        }
        self.nav += 1;
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        theme::see_through(false, cx);
        cx.notify();
        // o vídeo só some depois que a tela seguinte foi desenhada, senão a área de trabalho pisca atrás
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let _ = this.update(cx, |this, _| {
                if this.player().is_none() {
                    this.host.show(false);
                }
            });
        })
        .detach();
    }

    pub fn open_player(
        &mut self,
        anime: Anime,
        episode: u32,
        target: Option<EpKey>,
        releases: Vec<Candidate>,
        other_seasons: Vec<Candidate>,
        idx: usize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // com o player aberto é a mesma entidade que troca: com duas, o `stop` atrasado do antigo pararia o novo
        if let Some(player) = self.player() {
            let root = cx.weak_entity();
            return window.defer(cx, move |window, cx| {
                // a pessoa pode ter voltado antes
                if root.upgrade().is_some_and(|r| r.read(cx).player().is_some_and(|p| p == player)) {
                    player.update(cx, |p, cx| p.switch(episode, target, releases, other_seasons, idx, auto, window, cx));
                }
            });
        }
        let episodes = match self.history.current() {
            Screen::Episodes(e) => Some(e.clone()),
            _ => None,
        };
        let (shared, root, host) = (self.shared.clone(), cx.weak_entity(), self.host.clone());
        let player = cx.new(|cx| {
            let mut p = PlayerView::new(shared, root, host, episodes, anime, episode, target, releases, other_seasons, auto, window, cx);
            p.start(idx, window, cx);
            p
        });
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        theme::see_through(true, cx);
        let focus = player.read(cx).focus_handle();
        window.focus(&focus, cx);
        self.go(Screen::Player(player), cx);
    }

    /// Caminho escondido de teste (só debug): `NAGARE_DEBUG_TORRENT=<url do .torrent>` toca direto.
    fn debug_play(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = "[Debug] Teste - 01 (1080p)".to_string();
        let release = crate::release::parse(&title);
        let item = crate::nyaa::Item { title, torrent_url: url, ..Default::default() };
        let anime = Anime { title: "Teste".into(), romaji: "Teste".into(), episodes: Some(1), ..Default::default() };
        self.open_player(anime, 1, None, vec![Candidate { item, release }], Vec::new(), 0, false, window, cx);
    }
}

/// Sobe mpv e motor de torrent fora da thread da UI, e roda a limpeza do cache uma vez.
fn start_backend(shared: Shared, dir: PathBuf, window: &mut Window, cx: &mut Context<Nagare>) {
    cx.spawn_in(window, async move |this, cx| {
        let s = shared.clone();
        let mpv_dir = data_dir().join("mpv");
        let baixar = s.player.exe.starts_with(&mpv_dir) && setup::needs_install(&mpv_dir);
        if baixar {
            let _ = this.update_in(cx, |_, window, cx| {
                ui::toast("Baixando o player pela primeira vez (cerca de 35 MB). O app abre quando terminar.", window, cx);
            });
        }
        let erro = cx
            .background_executor()
            .spawn(async move {
                // Um mpv que falha não impede o motor de subir.
                let instalado = if baixar { setup::install(&s, &mpv_dir).await } else { Ok(()) };
                let mpv_erro = match instalado {
                    Err(e) => Some(format!("Não consegui baixar o player: {e}. Rode scripts\\setup-mpv.ps1 ou tente de novo mais tarde.")),
                    Ok(()) => s.player.open().err().map(|e| format!("{e:#}")),
                };
                let shader_erro = quality::install(&dir.join("shaders")).err().map(|e| format!("Não consegui preparar a melhoria de imagem: {e}"));
                let engine_erro = match Engine::start(dir.join("anime-cache"), s.db.allow_upload()) {
                    Ok(engine) => {
                        cache::sweep(&s.db, &engine, cache::cap_bytes(s.db.cache_cap_gb()));
                        let _ = s.engine.set(engine);
                        None
                    }
                    Err(e) => Some(format!("Não consegui iniciar o torrent: {e}")),
                };
                mpv_erro.or(engine_erro).or(shader_erro)
            })
            .await;
        let _ = this.update_in(cx, |this, window, cx| {
            if let Some(e) = erro {
                ui::toast(e, window, cx);
            } else if cfg!(debug_assertions)
                && let Ok(url) = std::env::var("NAGARE_DEBUG_TORRENT")
            {
                this.debug_play(url, window, cx);
            }
        });
    })
    .detach();
}

fn fit_text(window: &mut Window, cx: &mut gpui::App) {
    let monitor = window.display(cx).map_or(1920., |d| f32::from(d.bounds().size.width));
    let size = theme::font_size(monitor, f32::from(window.viewport_size().width));
    if Theme::global(cx).font_size != size {
        Theme::global_mut(cx).font_size = size;
        cx.refresh_windows();
    }
}

impl Render for Nagare {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shared.art.update(cx, |a, _| a.next_frame());
        let p = Paleta::get(cx);
        let root = cx.weak_entity();
        let mouse_back = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Navigate(NavigationDirection::Back) {
                        let _ = root.update(cx, |this, cx| this.back(window, cx));
                    }
                });
            },
        )
        .absolute();
        let content = match self.history.current() {
            Screen::Home => self.home.clone().into_any_element(),
            Screen::Library(l) => l.clone().into_any_element(),
            Screen::Episodes(e) => e.clone().into_any_element(),
            Screen::Player(p) => p.clone().into_any_element(),
            Screen::Groups(g) => g.clone().into_any_element(),
            Screen::Settings(s) => s.clone().into_any_element(),
        };
        let player = self.player().is_some();
        let body = if player {
            div().flex_1().min_h_0().child(content)
        } else {
            let panel = shape::surface(rems(0.75), p.painel, p.contorno, None)
                .size_full()
                // o GPUI só recorta em retângulo: o canto do conteúdo fica por conta do recuo das telas
                .child(div().relative().size_full().overflow_hidden().rounded(rems(0.75)).child(content));
            div().flex_1().min_h_0().mx(rems(0.5)).mb(rems(0.5)).child(panel)
        };
        let bar = (!player).then(|| self.render_bar(window, cx));
        let search = (!player && self.search.read(cx).open).then(|| self.search.clone());
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .when(!player, |d| d.bg(p.moldura))
            .text_color(p.texto)
            .child(mouse_back)
            .children(bar)
            .child(body)
            .children(search)
    }
}
