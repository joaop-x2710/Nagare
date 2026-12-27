pub mod account;
pub mod art;
pub mod episodes;
pub mod filters;
pub mod groups;
pub mod home;
pub mod library;
pub mod player_bar;
pub mod player_menu;
pub mod player_panel;
pub mod player_view;
pub mod search;
pub mod settings;
pub mod shape;
pub mod shell;
pub mod theme;

use gpui::{App, Div, Hsla, Pixels, SharedString, Window, div, prelude::*, px, relative, rems, white};
use gpui_component::{
    Icon, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    notification::Notification,
};

pub fn icon(name: &str) -> Icon {
    Icon::default().path(format!("icons/{name}.svg"))
}

pub fn toast(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(notice(cx).message(msg), cx);
}

pub fn toast_action(
    msg: impl Into<SharedString>,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (msg, action) = (msg.into(), std::rc::Rc::new(action));
    let note = notice(cx).content(move |_, _, cx| {
        let p = theme::Paleta::get(cx);
        let shade = p.escuro.opacity(0.1);
        let variant = ButtonCustomVariant::new(cx).color(shade).foreground(p.escuro).hover(p.escuro.opacity(0.18)).active(shade);
        let action = action.clone();
        let button = Button::new("aviso-acao")
            .custom(variant)
            .bg(shade)
            .rounded(px(999.))
            .h(rems(2.25))
            .px(rems(1.))
            .icon(icon("undo-2"))
            .label(label)
            .on_click(cx.listener(move |note, _, window, cx| {
                note.dismiss(window, cx);
                action(window, cx);
            }));
        div().flex().items_center().gap_3().child(div().flex_1().child(msg.clone())).child(button).into_any_element()
    });
    window.push_notification(note, cx);
}

fn notice(cx: &App) -> Notification {
    let p = theme::Paleta::get(cx);
    Notification::new().bg(p.texto).text_color(p.escuro).rounded(rems(1.5))
}

pub fn panel_width(window: &Window) -> Pixels {
    window.viewport_size().width - window.rem_size()
}

pub fn progress_bar(ratio: f32, color: Hsla) -> Div {
    div()
        .h(rems(0.3125))
        .rounded(px(999.))
        .overflow_hidden()
        .bg(white().opacity(0.18))
        .child(div().h_full().rounded(px(999.)).w(relative(ratio.clamp(0., 1.))).bg(color))
}
