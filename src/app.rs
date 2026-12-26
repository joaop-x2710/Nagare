//! Estado do app e a ponte entre a thread do GPUI e o que bloqueia ou precisa de tokio.
use std::{
    future::Future,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock},
    time::Duration,
};

use gpui::{Context, DispatchPhase, Entity, KeyDownEvent, Window, canvas, div, prelude::*};
use gpui_component::ActiveTheme as _;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::SetFocus};

use crate::{
    cache,
    db::Db,
    meta::{Anime, EpKey},
    nyaa::Candidate,
    player::{host::Host, mpv::{Mpv, MpvEvent}},
    setup,
    torrent::Engine,
    ui::{
        self, episodes::EpisodesView, groups::GroupsView, library::LibraryView, player_view::PlayerView, search::SearchView,
        settings::SettingsView,
    },
};

/// O que todas as telas usam. Barato de clonar.
#[derive(Clone)]
pub struct Shared {
    pub http: reqwest::Client,
    rt: Arc<tokio::runtime::Runtime>,
    pub db: Arc<Db>,
    /// Sobem em segundo plano ao abrir o app; vazios até lá.
    pub engine: Arc<OnceLock<Engine>>,
    pub mpv: Arc<OnceLock<Mpv>>,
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
}

/// `%LOCALAPPDATA%\Nagare`
pub fn data_dir() -> PathBuf {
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

pub enum Screen {
    Search,
    Library(Entity<LibraryView>),
    Episodes(Entity<EpisodesView>),
    Player(Entity<PlayerView>),
    Groups(Entity<GroupsView>),
    Settings(Entity<SettingsView>),
}

pub struct Nagare {
    shared: Shared,
    search: Entity<SearchView>,
    screen: Screen,
    host: Rc<Host>,
    gpui_hwnd: isize,
}

impl Nagare {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = data_dir();
        std::fs::create_dir_all(&dir).expect("criando %LOCALAPPDATA%\\Nagare");
        let shared = Shared {
            http: reqwest::Client::builder().timeout(Duration::from_secs(15)).build().expect("cliente HTTP"),
            rt: Arc::new(tokio::runtime::Runtime::new().expect("runtime tokio")),
            db: Arc::new(Db::open(&dir.join("nagare.db")).expect("abrindo nagare.db")),
            engine: Arc::default(),
            mpv: Arc::default(),
        };
        let RawWindowHandle::Win32(h) = window.window_handle().expect("HWND da janela").as_raw() else {
            unreachable!("só Windows")
        };
        let host = Rc::new(Host::new(HWND(h.hwnd.get() as *mut _)).expect("janela do vídeo"));
        start_backend(shared.clone(), host.hwnd().0 as isize, dir, window, cx);
        let root = cx.weak_entity();
        Nagare {
            search: cx.new(|cx| SearchView::new(shared.clone(), root, window, cx)),
            shared,
            screen: Screen::Search,
            host,
            gpui_hwnd: h.hwnd.get(),
        }
    }

    pub fn show_search(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Search;
        cx.notify();
    }

    pub fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        self.screen = Screen::Library(cx.new(|cx| LibraryView::new(shared, root, window, cx)));
        cx.notify();
    }

    pub fn open_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        self.screen = Screen::Groups(cx.new(|cx| GroupsView::new(shared, root, window, cx)));
        cx.notify();
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        self.screen = Screen::Settings(cx.new(|cx| SettingsView::new(shared, root, window, cx)));
        cx.notify();
    }

    pub fn open_episodes(&mut self, anime: Anime, progress: u32, window: &mut Window, cx: &mut Context<Self>) {
        let library = match &self.screen {
            Screen::Library(l) => Some(l.clone()),
            _ => None,
        };
        let (shared, root) = (self.shared.clone(), cx.weak_entity());
        self.screen = Screen::Episodes(cx.new(|cx| EpisodesView::new(shared, root, anime, progress, library, window, cx)));
        cx.notify();
    }

    /// Volta dos episódios pra lista da pessoa (ou pra busca, se não veio dela).
    pub fn close_episodes(&mut self, library: Option<Entity<LibraryView>>, cx: &mut Context<Self>) {
        self.screen = library.map_or(Screen::Search, Screen::Library);
        cx.notify();
    }

    /// Volta do player pra lista de episódios (ou pra busca, se não veio de uma).
    pub fn close_player(&mut self, episodes: Option<Entity<EpisodesView>>, cx: &mut Context<Self>) {
        self.screen = match episodes {
            Some(e) => {
                e.update(cx, |e, cx| e.refresh_watched(cx));
                Screen::Episodes(e)
            }
            None => Screen::Search,
        };
        cx.notify();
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
        let episodes = match &self.screen {
            Screen::Episodes(e) => Some(e.clone()),
            _ => None,
        };
        let (shared, root, host) = (self.shared.clone(), cx.weak_entity(), self.host.clone());
        let player = cx.new(|cx| {
            let mut p = PlayerView::new(shared, root, host, episodes, anime, episode, target, releases, other_seasons, auto);
            p.start(idx, window, cx);
            p
        });
        self.screen = Screen::Player(player);
        cx.notify();
    }

    /// O mpv (tecla f, duplo clique, uosc, Esc) pede tela cheia por `fullscreen`; quem muda a janela é o GPUI.
    fn watch_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mpv) = self.shared.mpv.get() else { return };
        let events = mpv.events();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let want = events.try_iter().filter_map(|e| if let MpvEvent::Fullscreen(f) = e { Some(f) } else { None }).last();
                if let Some(want) = want {
                    let _ = this.update_in(cx, |_, window, cx| {
                        if window.is_fullscreen() != want {
                            window.toggle_fullscreen();
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// Caminho escondido de teste (só debug): `NAGARE_DEBUG_TORRENT=<url do .torrent>` toca direto.
    fn debug_play(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = "[Debug] Teste - 01 (1080p)".to_string();
        let release = crate::release::parse(&title);
        let item = crate::nyaa::Item { title, torrent_url: url, ..Default::default() };
        let anime = Anime {
            id: 0,
            title: "Teste".into(),
            romaji: "Teste".into(),
            english: None,
            cover: String::new(),
            episodes: Some(1),
            next_airing: None,
            upcoming: false,
        };
        self.open_player(anime, 1, None, vec![Candidate { item, release }], Vec::new(), 0, false, window, cx);
    }
}

/// Sobe mpv e motor de torrent fora da thread da UI, e roda a limpeza do cache uma vez.
fn start_backend(shared: Shared, host: isize, dir: PathBuf, window: &mut Window, cx: &mut Context<Nagare>) {
    cx.spawn_in(window, async move |this, cx| {
        let s = shared.clone();
        let mpv_path = mpv_exe();
        let mpv_dir = data_dir().join("mpv");
        let baixar = mpv_path.starts_with(&mpv_dir) && setup::needs_install(&mpv_dir);
        if baixar {
            let _ = this.update_in(cx, |_, window, cx| {
                ui::toast_info("Baixando o player pela primeira vez (cerca de 70 MB). O app abre quando terminar.", window, cx);
            });
        }
        let erro = cx
            .background_executor()
            .spawn(async move {
                // O mpv vem antes: quando o motor aparece, o mpv já abriu ou já falhou (o `open()` conta com isso).
                // Um mpv que falha não impede o motor de subir.
                let instalado = if baixar { setup::install(&s, &mpv_dir).await } else { Ok(()) };
                let mpv_erro = match instalado {
                    Err(e) => Some(format!("Não consegui baixar o player: {e}. Rode scripts\\setup-mpv.ps1 ou tente de novo mais tarde.")),
                    Ok(()) => match Mpv::spawn(&mpv_path, host, &crate::player::pipe_name()) {
                        Ok(mpv) => {
                            let _ = s.mpv.set(mpv);
                            None
                        }
                        Err(e) => Some(format!("Não consegui abrir o mpv: {e}")),
                    },
                };
                let engine_erro = match Engine::start(dir.join("anime-cache"), s.db.allow_upload()) {
                    Ok(engine) => {
                        cache::sweep(&s.db, &engine, cache::cap_bytes(s.db.cache_cap_gb()));
                        let _ = s.engine.set(engine);
                        None
                    }
                    Err(e) => Some(format!("Não consegui iniciar o torrent: {e}")),
                };
                mpv_erro.or(engine_erro)
            })
            .await;
        let _ = this.update_in(cx, |this, window, cx| {
            this.watch_fullscreen(window, cx);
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

impl Render for Nagare {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hwnd = self.gpui_hwnd;
        let mpv = self.shared.mpv.clone();
        let teclas = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_key_event(move |e: &KeyDownEvent, phase, window, cx| {
                    let key = e.keystroke.key.as_str();
                    let fs = window.is_fullscreen();
                    if phase != DispatchPhase::Bubble || !(key == "f11" || (key == "escape" && fs)) {
                        return;
                    }
                    if mpv.get().is_none() {
                        return window.toggle_fullscreen();
                    }
                    let mpv = mpv.clone();
                    cx.background_executor()
                        .spawn(async move {
                            if let Some(mpv) = mpv.get() {
                                mpv.set_fullscreen(!fs);
                            }
                        })
                        .detach();
                });
            },
        )
        .absolute();
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Clicar no GPUI não tira o foco Win32 do mpv sozinho: o teclado volta pra janela do GPUI.
            // (Clique no vídeo cai no host, que dá o foco ao mpv.)
            .capture_any_mouse_down(move |_, _, _| unsafe {
                let _ = SetFocus(Some(HWND(hwnd as *mut _)));
            })
            .child(teclas)
            .child(match &self.screen {
                Screen::Search => self.search.clone().into_any_element(),
                Screen::Library(l) => l.clone().into_any_element(),
                Screen::Episodes(e) => e.clone().into_any_element(),
                Screen::Player(p) => p.clone().into_any_element(),
                Screen::Groups(g) => g.clone().into_any_element(),
                Screen::Settings(s) => s.clone().into_any_element(),
            })
    }
}
