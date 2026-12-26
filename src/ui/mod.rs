pub mod account;
pub mod episodes;
pub mod groups;
pub mod player_view;
pub mod search;
pub mod settings;

use gpui::{App, SharedString, Window};
use gpui_component::{WindowExt as _, notification::Notification};

/// Aviso curto no canto da janela (erros de banco, mpv que não abriu...).
pub fn toast(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(msg), cx);
}

pub fn toast_info(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::info(msg), cx);
}

pub fn toast_ok(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(msg), cx);
}
