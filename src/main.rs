#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#![allow(clippy::too_many_arguments)]

mod anilist;
mod app;
mod cache;
mod date;
mod db;
mod imdb;
mod meta;
mod nyaa;
mod player;
mod release;
mod session;
mod setup;
mod skip;
mod torrent;
mod ui;

use std::{borrow::Cow, sync::Arc};

use gpui::{App, Bounds, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_component::{Root, Theme, ThemeMode};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow},
};

use crate::{
    db::Db,
    ui::{shell, theme},
};

macro_rules! fonts {
    ($($name:literal),+) => {
        vec![$(Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $name, ".ttf")).as_slice())),+]
    };
}

/// Demonstração: a janela só aparece depois de sair pra fora de qualquer monitor, e sem roubar o foco.
fn show_off_screen(window: &Window, cx: &App) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    // durante a criação o GPUI ainda não ouve o Windows e ficaria com o tamanho antigo
    cx.spawn(async move |_| unsafe {
        let _ = SetWindowPos(hwnd, None, -20000, 100, 1600, 900, SWP_NOACTIVATE | SWP_NOZORDER);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    })
    .detach();
}

fn main() {
    gpui_platform::application().with_assets(gpui_kit_assets::AllAssets).run(|cx: &mut App| {
        cx.text_system()
            .add_fonts(fonts!("Figtree-400", "Figtree-500", "Figtree-600", "Figtree-700", "MPLUSRounded1c-800"))
            .expect("fontes embutidas");
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        let dir = app::data_dir();
        std::fs::create_dir_all(&dir).expect("criando a pasta de dados");
        let db = Arc::new(Db::open(&dir.join("nagare.db")).expect("abrindo nagare.db"));
        theme::apply(theme::Prefs::load(&db), cx);
        let demo = app::demo_dir().is_some();
        let monitors: Vec<(f32, f32)> = cx.displays().iter().map(|d| {
            let s = d.bounds().size;
            (f32::from(s.width), f32::from(s.height))
        }).collect();
        // maximizada apareceria no monitor
        let (width, height, maximized) =
            if demo { (1600., 900., false) } else { shell::saved_window(db.setting("janela").as_deref(), &monitors) };
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(if maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) }),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("Nagare")),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(960.), px(620.))),
                focus: !demo,
                show: !demo,
                ..Default::default()
            },
            |window, cx| {
                if demo {
                    show_off_screen(window, cx);
                } else {
                    let db = db.clone();
                    window.on_window_should_close(cx, move |window, _| {
                        let state = window.window_bounds();
                        let maximized = matches!(state, WindowBounds::Maximized(_));
                        let s = state.get_bounds().size;
                        // shortcut: falha ao gravar só perde o tamanho da janela
                        let _ = db.set_setting("janela", &format!("{} {} {}", f32::from(s.width), f32::from(s.height), u8::from(maximized)));
                        true
                    });
                }
                let view = cx.new(|cx| app::Nagare::new(db, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .unwrap();
        // Janela única: fechou, o app sai (o job object derruba o mpv junto).
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        if !demo {
            cx.activate(true);
        }
    });
}
