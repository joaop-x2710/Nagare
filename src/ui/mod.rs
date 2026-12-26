pub mod account;
pub mod art;
pub mod episodes;
pub mod groups;
pub mod library;
pub mod player_view;
pub mod search;
pub mod settings;
pub mod shape;
pub mod shell;
pub mod theme;

use gpui::{App, SharedString, Window, prelude::*, rems};
use gpui_component::{Icon, WindowExt as _, notification::Notification};

pub fn icon(name: &str) -> Icon {
    Icon::default().path(format!("icons/{name}.svg"))
}

pub fn toast(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let p = theme::Paleta::get(cx);
    window.push_notification(Notification::new().message(msg).bg(p.texto).text_color(p.escuro).rounded(rems(1.5)), cx);
}
