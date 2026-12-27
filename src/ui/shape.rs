use gpui::{
    App, Bounds, Div, ElementId, HitboxBehavior, Hsla, PathBuilder, Pixels, Point, Rems, SharedString, Stateful, canvas, div, point,
    prelude::*, px, rems, transparent_black, white,
};
use gpui_component::{
    Sizable as _, Theme,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    oklch,
    tooltip::Tooltip,
};

use super::{library, theme::Paleta};
use crate::imdb::Rating;

const APPLE: [[f32; 2]; 10] = [
    [1.528_664_8, 0.],
    [1.088_493, 0.],
    [0.868_406_94, 0.],
    [0.631_493_8, 0.074_911_39],
    [0.372_823_83, 0.169_059_56],
    [0.169_059_56, 0.372_823_83],
    [0.074_911_39, 0.631_493_8],
    [0., 0.868_406_94],
    [0., 1.088_493],
    [0., 1.528_664_8],
];

/// Passado disso as curvas de dois cantos se cruzam.
fn limit_radius(r: f32, w: f32, h: f32) -> f32 {
    r.min(w.min(h) / 2. / APPLE[0][0]).max(0.)
}

fn squircle(b: Bounds<Pixels>, r: f32, mut p: PathBuilder) -> Option<gpui::Path<Pixels>> {
    let (x, y, w, h) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
    let r = limit_radius(r, w, h);
    let at = |c: usize, i: usize| -> Point<Pixels> {
        let i = if c % 2 == 1 { i } else { 9 - i };
        let (dx, dy) = (APPLE[i][0] * r, APPLE[i][1] * r);
        match c {
            0 => point(px(x + dx), px(y + dy)),
            1 => point(px(x + w - dx), px(y + dy)),
            2 => point(px(x + w - dx), px(y + h - dy)),
            _ => point(px(x + dx), px(y + h - dy)),
        }
    };
    p.move_to(at(0, 0));
    for c in 0..4 {
        p.line_to(at(c, 0));
        for k in [1, 4, 7] {
            p.cubic_bezier_to(at(c, k + 2), at(c, k), at(c, k + 1));
        }
    }
    p.close();
    p.build().ok()
}

pub fn surface(radius: Rems, color: Hsla, outline: Hsla, hover: Option<Hsla>) -> Div {
    let paint = canvas(
        |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
        move |b, hitbox, window, _| {
            let r = f32::from(radius.to_pixels(window.rem_size()));
            let color = hover.filter(|_| hitbox.is_hovered(window)).unwrap_or(color);
            if let Some(path) = squircle(b, r, PathBuilder::fill()) {
                window.paint_path(path, color);
            }
            if outline.a > 0. {
                let inner = Bounds::from_corners(b.origin + point(px(0.5), px(0.5)), b.bottom_right() - point(px(0.5), px(0.5)));
                if let Some(path) = squircle(inner, r, PathBuilder::stroke(px(1.))) {
                    window.paint_path(path, outline);
                }
            }
        },
    )
    .absolute()
    .inset_0();
    // O hover vazio faz o GPUI redesenhar quando o mouse entra e sai.
    div().relative().when(hover.is_some(), |d| d.hover(|s| s)).child(paint)
}

fn capsule(id: impl Into<ElementId>, color: Hsla, text: Hsla, hover: Hsla, cx: &App) -> Button {
    let variant = ButtonCustomVariant::new(cx).color(color).foreground(text).hover(hover).active(hover);
    // o componente pinta a cor de repouso de uma variante própria a 20%: o `bg` devolve a cor cheia
    // o kit desenha o ícone a 75% do tamanho e ignora outro: aqui ele sai com 1.125rem e o texto com 1rem
    let size = Theme::global(cx).font_size * 1.5;
    Button::new(id)
        .with_size(size)
        .custom(variant)
        .bg(color)
        .rounded(px(999.))
        .h(rems(2.25))
        .px(rems(1.125))
        .font_weight(gpui::FontWeight::SEMIBOLD)
}

pub fn primary(id: impl Into<ElementId>, cx: &App) -> Button {
    let p = Paleta::get(cx);
    capsule(id, p.texto, p.escuro, white(), cx)
}

pub fn button(id: impl Into<ElementId>, cx: &App) -> Button {
    capsule(id, white().opacity(0.1), Paleta::get(cx).texto, white().opacity(0.17), cx)
}

pub fn ghost(id: impl Into<ElementId>, cx: &App) -> Button {
    capsule(id, transparent_black(), Paleta::get(cx).suave, white().opacity(0.08), cx)
}

pub fn tab(id: impl Into<ElementId>, current: bool, cx: &App) -> Button {
    let p = Paleta::get(cx);
    let (color, text, hover) = if current { (p.alto, p.texto, p.alto) } else { (transparent_black(), p.suave, p.cartao) };
    capsule(id, color, text, hover, cx).px(rems(1.))
}

pub fn chip(id: impl Into<ElementId>, active: bool, cx: &App) -> Button {
    let p = Paleta::get(cx);
    let (color, text, hover) = if active { (p.acento_fraco, p.acento, p.acento_fraco) } else { (p.cartao, p.suave, p.alto) };
    capsule(id, color, text, hover, cx)
}

pub fn icon_button(id: impl Into<ElementId>, icon: &str, cx: &App) -> Button {
    let p = Paleta::get(cx);
    capsule(id, transparent_black(), p.suave, p.cartao, cx).icon(super::icon(icon)).size(rems(2.25)).px_0()
}

pub fn badge(text: impl Into<SharedString>, new: bool, cx: &App) -> Div {
    let p = Paleta::get(cx);
    let (color, fg) = if new { (p.acento_fraco, p.acento) } else { (white().opacity(0.09), p.suave) };
    div()
        .px(rems(0.625))
        .py(rems(0.1875))
        .rounded(px(999.))
        .bg(color)
        .text_color(fg)
        .text_size(rems(0.875))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(crate) fn thousands(n: u32) -> String {
    let digits = n.to_string();
    digits.chars().enumerate().flat_map(|(i, c)| (i > 0 && (digits.len() - i).is_multiple_of(3)).then_some('.').into_iter().chain([c])).collect()
}

/// Estrela cheia: o Lucide só traz o contorno.
fn star() -> Div {
    let paint = canvas(
        |_, _, _| {},
        |b, _, window, _| {
            let at = |i: usize| {
                let angle = std::f32::consts::PI * (i as f32 / 5. - 0.5);
                let r = if i.is_multiple_of(2) { 0.52 } else { 0.24 };
                b.origin + point(b.size.width * (0.5 + r * angle.cos()), b.size.height * (0.54 + r * angle.sin()))
            };
            let mut path = PathBuilder::fill();
            path.move_to(at(0));
            (1..10).for_each(|i| path.line_to(at(i)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, oklch(0.84, 0.13, 85.));
            }
        },
    );
    div().flex_shrink_0().size(rems(0.9375)).child(paint.size_full())
}

pub fn imdb(id: impl Into<ElementId>, rating: Rating, suffix: &'static str) -> Stateful<Div> {
    let noun = if rating.votes == 1 { "voto" } else { "votos" };
    let tip = SharedString::from(format!("Nota no IMDb, {} {noun}", thousands(rating.votes)));
    div()
        .id(id)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(rems(0.25))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(star())
        .child(format!("{}{suffix}", library::decimal(f64::from(rating.tenths) / 10.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn votos_com_ponto_de_milhar() {
        assert_eq!([0, 7, 999, 1234, 62503, 1_000_000].map(thousands), ["0", "7", "999", "1.234", "62.503", "1.000.000"]);
    }

    #[test]
    fn raio_cabe_no_menor_lado() {
        assert_eq!(limit_radius(20., 300., 140.), 20.);
        let r = limit_radius(100., 300., 40.);
        assert!((r - 40. / 2. / 1.528_664_8).abs() < 1e-4);
        assert!(r * APPLE[0][0] * 2. <= 40.001);
        assert_eq!(limit_radius(10., 0., 40.), 0.);
    }
}
