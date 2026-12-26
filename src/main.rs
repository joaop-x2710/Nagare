#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#![allow(clippy::too_many_arguments)]

mod anilist;
mod app;
mod cache;
mod date;
mod db;
mod meta;
mod nyaa;
mod player;
mod release;
mod setup;
mod torrent;
mod ui;

use gpui::{App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_component::{Root, Theme, ThemeMode};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        let bounds = Bounds::centered(None, size(px(1100.), px(680.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("Nagare")),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| app::Nagare::new(window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .unwrap();
        // Janela única: fechou, o app sai (o job object derruba o mpv junto).
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
