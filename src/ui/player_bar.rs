use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ClickEvent, Context, DispatchPhase, Div, ElementId, FocusHandle,
    FontFeatures, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels, Point,
    SharedString, Stateful, Window, canvas, div, ease_out_quint, img, linear_color_stop, linear_gradient, point, prelude::*, px,
    relative, rems, white,
};
use gpui_component::{Sizable as _, slider::Slider, spinner::Spinner, tooltip::Tooltip};

use super::{
    icon,
    player_menu::Menu,
    player_panel::Panel,
    player_view::PlayerView,
    shape, shell,
    theme::Paleta,
};
use crate::{player::mpv::Chapter, torrent::Stats};

const ROUNDED: &str = "Rounded Mplus 1c";
/// Sem o mouse mexer por esse tempo, com o vídeo tocando, a barra some.
const IDLE: Duration = Duration::from_secs(3);
const FADE: Duration = Duration::from_millis(200);
const FLASH: Duration = Duration::from_millis(450);
/// `paused-for-cache` mais curto que isso nem aparece.
const BUFFERING: Duration = Duration::from_millis(700);

/// O que a barra guarda entre um desenho e outro.
pub(super) struct Bar {
    moved: Instant,
    mouse: Point<Pixels>,
    visible: bool,
    changed: Instant,
    fades: u32,
    /// Tempo escolhido enquanto a pessoa arrasta a linha.
    drag: Option<f64>,
    hover: Option<f64>,
    /// Destino do último pulo, até o mpv chegar lá.
    seek: Option<(f64, Instant)>,
    track: Rc<Cell<Bounds<Pixels>>>,
    over_volume: bool,
    volume_focus: FocusHandle,
    flash: Option<(bool, Instant)>,
    flashes: u32,
    pub(super) stepping: bool,
    playing_since: Option<Instant>,
    buffering_since: Option<Instant>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Wait {
    title: SharedString,
    detail: Option<SharedString>,
    spin: bool,
}

impl Bar {
    pub(super) fn new(cx: &mut App) -> Bar {
        Bar {
            moved: Instant::now(),
            mouse: Point::default(),
            visible: true,
            changed: Instant::now(),
            fades: 0,
            drag: None,
            hover: None,
            seek: None,
            track: Rc::default(),
            over_volume: false,
            volume_focus: cx.focus_handle(),
            flash: None,
            flashes: 0,
            stepping: false,
            playing_since: None,
            buffering_since: None,
        }
    }

    /// Outro arquivo: nada do anterior vale.
    pub(super) fn reset(&mut self) {
        (self.drag, self.hover, self.seek, self.flash) = (None, None, None, None);
        (self.stepping, self.playing_since, self.buffering_since) = (false, None, None);
        self.moved = Instant::now();
    }

    pub(super) fn poke(&mut self) {
        self.moved = Instant::now();
    }

    pub(super) fn seeked(&mut self) {
        self.seek = None;
    }

    /// O relógio mostra o destino até o mpv chegar.
    pub(super) fn seek_started(&mut self, to: f64) {
        self.seek = Some((to, Instant::now()));
    }

    pub(super) fn step(&mut self) {
        self.stepping = true;
        // o mpv ainda não avisou a pausa: a conta do "voltou a tocar" começa de novo
        self.playing_since = None;
    }

    pub(super) fn flash(&mut self, playing: bool) {
        self.flash = Some((playing, Instant::now()));
        self.flashes += 1;
    }

    pub(super) fn flashing(&self) -> bool {
        self.flash.is_some_and(|(_, at)| at.elapsed() < FLASH)
    }

    /// Uma volta do laço: larga o que já passou.
    pub(super) fn frame(&mut self, pause: bool, time: Option<f64>, waiting: Option<bool>) {
        if self.seek.is_some_and(|(to, at)| reached(time, to, at.elapsed())) {
            self.seek = None;
        }
        // o quadro a quadro solta a pausa por um instante: só um play de verdade esconde a pílula
        self.playing_since = if pause { None } else { self.playing_since.or_else(|| Some(Instant::now())) };
        if self.playing_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(300)) {
            self.stepping = false;
        }
        self.buffering_since = if waiting == Some(true) { self.buffering_since.or_else(|| Some(Instant::now())) } else { None };
    }

    pub(super) fn buffering(&self) -> bool {
        self.buffering_since.is_some_and(|t| t.elapsed() >= BUFFERING)
    }

    /// Passa a `wanted`; `true` enquanto há barra para desenhar (inclusive sumindo).
    pub(super) fn show(&mut self, wanted: bool, reduce_motion: bool) -> bool {
        if wanted != self.visible {
            (self.visible, self.changed) = (wanted, Instant::now());
            self.fades += 1;
        }
        wanted || (!reduce_motion && self.changed.elapsed() < FADE)
    }

    /// O mouse está na linha do tempo ou arrastando nela.
    pub(super) fn pointing(&self) -> bool {
        self.drag.is_some() || self.hover.is_some()
    }

    pub(super) fn may_hide(&self) -> bool {
        self.moved.elapsed() >= IDLE && self.drag.is_none() && !self.stepping
    }
}

/// O mpv chegou ao destino do pulo (ou desistimos de esperar).
fn reached(time: Option<f64>, to: f64, waited: Duration) -> bool {
    let waited = waited.as_secs_f64();
    waited >= 2. || time.is_some_and(|t| t >= to - 0.5 && t <= to + waited + 0.5)
}

/// Um pedaço por capítulo, em segundos; sem capítulo, um só.
fn segments(chapters: &[Chapter], duration: f64) -> Vec<(f64, f64)> {
    let mut cuts: Vec<f64> = chapters.iter().map(|c| c.time).filter(|&t| t > 0. && t < duration).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let starts = std::iter::once(0.).chain(cuts.iter().copied());
    starts.zip(cuts.iter().copied().chain([duration])).collect()
}

fn part(at: f64, (start, end): (f64, f64)) -> f32 {
    if end > start { ((at - start) / (end - start)).clamp(0., 1.) as f32 } else { 0. }
}

fn clock(seconds: f64, hours: bool) -> String {
    let s = seconds.max(0.) as u64;
    if hours { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

// o `estimated-frame-number` do mpv não avisa no quadro a quadro: sai do tempo
fn frame_label(time: f64, fps: Option<f64>) -> String {
    let millis = (time.max(0.) * 1000.) as u64 % 1000;
    let text = format!("{},{millis:03}", clock(time, time >= 3600.));
    match fps {
        Some(fps) => format!("{text}  quadro {}", shape::thousands((time.max(0.) * fps).round() as u32)),
        None => text,
    }
}

pub(super) fn peers_line(st: &Stats) -> String {
    let who = if st.peers == 1 { "pessoa" } else { "pessoas" };
    let mbs = format!("{:.1}", st.down_bps as f64 / 1_000_000.).replace('.', ",");
    format!("{} {who} enviando, {mbs} MB por segundo", st.peers)
}

impl Wait {
    pub(super) fn new(title: impl Into<SharedString>, detail: Option<SharedString>, spin: bool) -> Wait {
        Wait { title: title.into(), detail, spin }
    }
}

/// Tocar e pausar cheios: o Lucide só traz o contorno.
fn glyph(play: bool, size: f32) -> Div {
    let paint = canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let at = |x: f32, y: f32| b.origin + point(b.size.width * (x / 24.), b.size.height * (y / 24.));
            let shapes: &[&[(f32, f32)]] = if play {
                &[&[(6., 3.5), (20.5, 12.), (6., 20.5)]]
            } else {
                &[&[(5.5, 4.), (10., 4.), (10., 20.), (5.5, 20.)], &[(14., 4.), (18.5, 4.), (18.5, 20.), (14., 20.)]]
            };
            for shape in shapes {
                let mut path = PathBuilder::fill();
                path.move_to(at(shape[0].0, shape[0].1));
                shape[1..].iter().for_each(|&(x, y)| path.line_to(at(x, y)));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, white());
                }
            }
        },
    );
    div().flex_shrink_0().size(rems(size)).child(paint.size_full())
}

/// O `.bt` do protótipo.
pub(super) fn button(id: impl Into<ElementId>, tip: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    plain_button(id, tip, cx).hover(|d| d.bg(white().opacity(0.14)))
}

/// Botão de um menu aberto: aceso e sem a dica, que ficaria por cima do menu.
pub(super) fn open_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    bare_button(id, label.into(), cx).bg(white().opacity(0.14))
}

/// Sem destaque ao passar o mouse: o botão apagado.
fn plain_button(id: impl Into<ElementId>, tip: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let tip: SharedString = tip.into();
    bare_button(id, tip.clone(), cx).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

fn bare_button(id: impl Into<ElementId>, label: SharedString, cx: &App) -> Stateful<Div> {
    shell::item(id, rems(1.5), cx)
        .flex_shrink_0()
        .relative()
        .size(rems(2.75))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(999.))
        .text_color(white())
        .aria_label(label)
}

pub(super) fn big(name: &str) -> gpui_component::Icon {
    icon(name).size(rems(1.6))
}

impl PlayerView {
    /// Cobre a janela inteira: guarda o retângulo do vídeo e ouve o mouse mesmo por cima dos outros elementos.
    pub(super) fn video_area(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (host, view) = (self.host.clone(), cx.entity());
        canvas(
            move |b: Bounds<Pixels>, window, _| {
                let s = window.scale_factor();
                let p = |v: Pixels| (f32::from(v) * s).round() as i32;
                host.set_bounds(p(b.origin.x), p(b.origin.y), p(b.size.width), p(b.size.height));
            },
            move |_, _, window, _| {
                let moved = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |this, cx| this.mouse_moved(e.position, window, cx));
                    }
                });
                // pela janela: a barra e os menus tapam o mouse para o que está atrás deles
                let pressed = view.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.click_count == 1 {
                        pressed.update(cx, |this, _| this.dismissed = None);
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if e.button == MouseButton::Left {
                        view.update(cx, |this, cx| this.drop_drag(e.position, cx));
                    }
                    // depois de um clique o foco volta para o player, senão o espaço repete o último botão
                    let view = view.clone();
                    window.defer(cx, move |window, cx| view.read(cx).focus.clone().focus(window, cx));
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn time_at(&self, at: Point<Pixels>) -> f64 {
        let track = self.bar.track.get();
        let frac = f32::from(at.x - track.origin.x) / f32::from(track.size.width).max(1.);
        f64::from(frac.clamp(0., 1.)) * self.state.duration.unwrap_or(0.)
    }

    fn mouse_moved(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // o Windows manda movimento sozinho quando uma janela muda embaixo do cursor
        if at == self.bar.mouse {
            return;
        }
        self.bar.mouse = at;
        self.bar.poke();
        if self.bar.drag.is_some() {
            let time = self.time_at(at);
            self.bar.drag = Some(time);
            self.want_thumb(time);
            cx.notify();
        } else if !self.bar.visible && self.wants_bar(window, cx) {
            cx.notify();
        }
    }

    fn drop_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.bar.drag.take().is_none() {
            return;
        }
        self.seek_to(self.time_at(at), cx);
    }

    pub(super) fn shown_time(&self) -> f64 {
        self.bar.drag.or(self.bar.seek.map(|(to, _)| to)).or(self.state.time).unwrap_or(0.)
    }

    fn timeline(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let duration = self.state.duration.unwrap_or(0.);
        let at = self.shown_time();
        let cached = if self.complete { duration } else { self.state.cached.unwrap_or(0.) };
        let pointed = self.bar.drag.or(self.bar.hover).filter(|_| duration > 0.);
        let accent = Paleta::get(cx).acento;
        let whole = (0., duration);
        let parts = segments(&self.state.chapters, duration).into_iter().map(|seg| {
            let tall = pointed.is_some_and(|t| t >= seg.0 && t <= seg.1);
            let fill = |frac: f32| div().absolute().left_0().top_0().bottom_0().w(relative(frac));
            let mut piece = div()
                .relative()
                .flex_basis(px(0.))
                .min_w_0()
                .h(px(if tall { 8. } else { 4. }))
                .rounded(px(if tall { 4. } else { 2. }))
                .overflow_hidden()
                .bg(white().opacity(0.24))
                .child(fill(part(cached, seg)).bg(white().opacity(0.32)))
                .child(fill(part(at, seg)).bg(accent));
            // com soma menor que 1 o flex não enche a linha (duração ainda desconhecida)
            piece.style().flex_grow = Some((seg.1 - seg.0).max(1.) as f32);
            piece
        });
        let track = self.bar.track.clone();
        let measure = canvas(move |b, _, _| track.set(b), |_, _, _, _| {}).absolute().inset_0();
        let ball = pointed.map(|_| {
            div().absolute().left(relative(part(at, whole))).top(rems(0.375)).ml(rems(-0.5)).size(rems(1.)).rounded_full().bg(accent)
        });
        let tip = pointed.map(|t| {
            let width = f32::from(self.bar.track.get().size.width);
            let chapter = self.state.chapters.iter().rev().find(|c| c.time <= t).map(|c| c.title.clone()).filter(|c| !c.is_empty());
            let image = self.thumb(t);
            let box_width = if image.is_some() { 14. } else { 16. } * f32::from(self.rem);
            let left = (width * part(t, whole) - box_width / 2.).clamp(0., (width - box_width).max(0.));
            div()
                .absolute()
                .bottom(rems(2.1))
                .left(px(left))
                .w(px(box_width))
                .flex()
                .flex_col()
                .items_center()
                .text_size(rems(0.95))
                .children(image.map(|image| {
                    div()
                        .mb(rems(0.5))
                        .w(rems(14.))
                        .h(rems(7.875))
                        .rounded(rems(0.9))
                        .border_2()
                        .border_color(white().opacity(0.85))
                        .bg(gpui::black())
                        .child(img(image).size_full().rounded(rems(0.8)).object_fit(ObjectFit::Contain))
                }))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(clock(t, duration >= 3600.)))
                .children(chapter.map(|c| div().text_color(white().opacity(0.8)).child(c)))
        });
        div()
            .id("tempo")
            .relative()
            .h(rems(1.75))
            .mb(rems(0.35))
            .flex()
            .items_center()
            .gap(px(3.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if this.state.duration.is_some() {
                        this.bar.drag = Some(this.time_at(e.position));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let time = this.time_at(e.position);
                this.bar.hover = Some(time);
                this.want_thumb(time);
                cx.notify();
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.bar.hover = None;
                    cx.notify();
                }
            }))
            .children(parts)
            .child(measure)
            .children(ball)
            .children(tip)
    }

    fn bottom(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let playing = !self.state.pause;
        let next = self.has_next(cx);
        let fullscreen = window.is_fullscreen();
        let muted = self.state.mute || self.volume == 0;
        let duration = self.state.duration.unwrap_or(0.);
        let hours = duration >= 3600.;
        // menos de 36rem de linha, descontado o recuo dos lados
        let narrow = f32::from(window.viewport_size().width) / f32::from(self.rem) - self.side() - 3. < 36.;

        let play = button("tocar", if playing { "Pausar (espaço)" } else { "Tocar (espaço)" }, cx)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
            .child(glyph(!playing, 1.9));
        let skip = |id: &'static str, name: &str, tip: &'static str, by: i32, cx: &mut Context<Self>| {
            button(id, tip, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.skip(by, cx)))
                .child(big(name))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .pt(rems(0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(rems(0.58))
                        .font_weight(FontWeight::BOLD)
                        .child("10"),
                )
        };
        let back = skip("menos", "rotate-ccw", "Voltar 10 segundos (←)", -10, cx);
        let forward = skip("mais10", "rotate-cw", "Avançar 10 segundos (→)", 10, cx);
        let tip = if next { format!("Episódio {} (N)", self.episode + 1) } else { "Não há próximo episódio".into() };
        let following = if next {
            button("proximo", tip, cx).on_click(cx.listener(|this, _, window, cx| this.next_episode(window, cx)))
        } else {
            plain_button("proximo", tip, cx).opacity(0.35).cursor_default()
        }
        .child(big("skip-forward"));
        let open = self.bar.over_volume || self.bar.volume_focus.contains_focused(window, cx);
        let volume = div()
            .id("volume")
            .track_focus(&self.bar.volume_focus)
            .flex()
            .items_center()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.bar.over_volume = *over;
                cx.notify();
            }))
            .child(
                button("mudo", if muted { "Ligar o som (M)" } else { "Tirar o som (M)" }, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.mute(cx)))
                    .child(big(if muted { "volume-x" } else { "volume-2" })),
            )
            // fechado continua na tela (largura zero) para o Tab chegar nele
            .child(
                div()
                    .overflow_hidden()
                    .map(|d| if open { d.w(rems(6.75)).pl(rems(0.25)).pr(rems(0.5)) } else { d.w_0().opacity(0.) })
                    .child(Slider::new(&self.volume_slider).w(rems(6.)).bg(white()).text_color(white()).accessibility_label("Volume")),
            );
        let time = div()
            .ml(rems(0.6))
            .flex()
            .gap(rems(0.3))
            .whitespace_nowrap()
            .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
            .child(clock(self.shown_time(), hours))
            .children((!narrow).then(|| div().text_color(white().opacity(0.65)).child(format!("/ {}", clock(duration, hours)))));
        let quality = self.quality_button(narrow, cx);
        let episodes = self.episodes.is_some().then(|| {
            let (id, tip) = ("lista", "Episódios (E)");
            let base = if self.panel == Some(Panel::Episodes) { open_button(id, tip, cx) } else { button(id, tip, cx) };
            base.on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.toggle_panel(Panel::Episodes, matches!(e, ClickEvent::Keyboard(_)), window, cx)
            }))
            .child(big("list-video"))
        });
        let tracks = self.menu_button(Menu::Tracks, "faixas", "Áudio e legenda (C)", cx).child(big("captions"));
        let more = self.menu_button(Menu::More, "mais", "Mais", cx).child(big("ellipsis"));
        let full = button("cheia", if fullscreen { "Sair da tela cheia (F)" } else { "Tela cheia (F)" }, cx)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx)))
            .child(big(if fullscreen { "minimize" } else { "maximize" }));
        div()
            .absolute()
            .left_0()
            .right(rems(self.side()))
            .bottom_0()
            .occlude()
            .px(rems(1.5))
            .pb(rems(1.1))
            .child(self.timeline(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rems(0.15))
                    .child(play)
                    .children((!narrow).then_some(back))
                    .children((!narrow).then_some(forward))
                    .children((!narrow).then_some(following))
                    .child(volume)
                    .child(time)
                    .child(div().flex_1())
                    .child(quality)
                    .child(tracks)
                    .children(episodes)
                    .child(more)
                    .child(full),
            )
    }

    /// Voltar e nome, por cima do vídeo e da tela de fim.
    pub(super) fn top(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let name = self.episodes.as_ref().and_then(|e| e.read(cx).episode_art(self.episode).1);
        let subtitle = match name {
            Some(name) => format!("Episódio {}: {name}", self.episode),
            None => format!("Episódio {}", self.episode),
        };
        let back = button("voltar", "Voltar", cx)
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))
            .child(big("arrow-left"));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right(rems(self.side()))
            .occlude()
            .flex()
            .items_center()
            .gap(rems(0.75))
            .pt(rems(0.9))
            .px(rems(1.))
            .when(!window.is_fullscreen(), |d| d.child(shell::drag_area()))
            .child(div().occlude().flex_shrink_0().child(back))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(ROUNDED)
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .text_size(rems(1.2))
                            .line_height(rems(1.56))
                            .truncate()
                            .child(self.anime.title.clone()),
                    )
                    .child(div().text_size(rems(0.95)).text_color(white().opacity(0.8)).truncate().child(subtitle)),
            )
    }

    fn waiting_screen(&self, wait: Wait, cx: &mut Context<Self>) -> Div {
        let open = |id: &'static str, label: &'static str, panel: Panel, cx: &mut Context<Self>| {
            shape::button(id, cx)
                .label(label)
                .h(rems(2.75))
                .px(rems(1.35))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.open_panel(panel, matches!(e, ClickEvent::Keyboard(_)), window, cx)
                }))
        };
        let file = self.choices.is_some().then(|| open("esperar-arquivo", "Escolher arquivo", Panel::Files, cx));
        let swap = self.can_swap().then(|| open("esperar-trocar", "Trocar release", Panel::Releases, cx));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(rems(0.9))
            .pl(rems(2.))
            .pr(rems(2. + self.side()))
            .bg(gpui::black().opacity(0.55))
            .text_center()
            .when(wait.spin, |d| {
                d.child(Spinner::new().icon(icon("loader-circle")).color(white()).with_size(px(2.75 * f32::from(self.rem))))
            })
            .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.35)).child(wait.title))
            .children(wait.detail.map(|t| div().mt(rems(-0.6)).max_w(rems(40.)).text_color(white().opacity(0.8)).child(t)))
            .child(div().flex().gap(rems(0.5)).children(file).children(swap))
    }

    /// Tudo o que fica por cima do vídeo.
    pub(super) fn overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let wanted = self.wants_bar(window, cx);
        let reduce = cx.reduce_motion();
        let draw = self.bar.show(wanted, reduce);
        let click = div()
            .id("video")
            .absolute()
            .inset_0()
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| match e.click_count() {
                // o clique que fechou um menu não pausa
                _ if this.dismissed.is_some() => {}
                1 => this.toggle(cx),
                // o segundo clique desfaz a pausa do primeiro
                2 => {
                    this.toggle(cx);
                    this.toggle_fullscreen(window, cx);
                }
                _ => {}
            }));
        let mut layers = vec![click.into_any_element()];
        if let Some(wait) = self.wait() {
            layers.push(self.waiting_screen(wait, cx).into_any_element());
        }
        if let Some((playing, _)) = self.bar.flash.filter(|_| self.bar.flashing() && !reduce) {
            let circle = div().rounded_full().bg(gpui::black().opacity(0.55)).flex().items_center().justify_center();
            let flash = circle.child(glyph(playing, 2.25)).with_animation(
                ("pisca", self.bar.flashes as usize),
                Animation::new(FLASH).with_easing(ease_out_quint()),
                |d, t| d.size(rems(5. * (0.85 + 0.4 * t))).opacity(1. - t),
            );
            layers.push(div().absolute().inset_0().flex().items_center().justify_center().child(flash).into_any_element());
        }
        if self.bar.stepping {
            let pill = div()
                .px(rems(1.1))
                .py(rems(0.45))
                .rounded_full()
                .bg(gpui::black().opacity(0.72))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                .child(frame_label(self.state.time.unwrap_or(0.), self.state.fps));
            // abaixo do topo, que fica à mostra enquanto está pausado
            // com a busca em curso, abaixo da pílula dela
            let top = if self.searching.is_some() { 7.25 } else { 4.5 };
            let at = div().absolute().left_0().right(rems(self.side())).top(rems(top)).flex().justify_center();
            layers.push(at.child(pill).into_any_element());
        }
        layers.extend(self.searching_pill().map(IntoElement::into_any_element));
        if draw {
            let shade = |angle: f32, height: f32, alpha: f32| {
                div().absolute().left_0().right_0().h(rems(height)).bg(linear_gradient(
                    angle,
                    linear_color_stop(gpui::black().opacity(0.), 0.),
                    linear_color_stop(gpui::black().opacity(alpha), 1.),
                ))
            };
            // sem vídeo aberto e parado num aviso, os botões de baixo não fariam nada
            let dead = self.mpv.is_none() && (self.trouble.is_some() || self.choices.is_some());
            let bottom = (!dead).then(|| self.bottom(window, cx));
            let chrome = div()
                .absolute()
                .inset_0()
                .child(shade(0., 9., 0.7).top_0())
                .children((!dead).then(|| shade(180., 9.5, 0.85).bottom_0()))
                .child(self.top(window, cx))
                .children(bottom);
            layers.push(if reduce {
                chrome.into_any_element()
            } else {
                chrome
                    .with_animation(("barra", self.bar.fades as usize), Animation::new(FADE), move |d, t| {
                        d.opacity(if wanted { t } else { 1. - t })
                    })
                    .into_any_element()
            });
        }
        layers.extend(self.corner(wanted, window, cx));
        layers.extend(self.menu_layer(window, cx));
        layers.extend(self.panel_layer(cx));
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn um_pedaco_por_capitulo() {
        let chapter = |time| Chapter { time, title: String::new() };
        assert_eq!(segments(&[], 100.), [(0., 100.)]);
        assert_eq!(segments(&[chapter(0.), chapter(20.), chapter(50.), chapter(200.)], 100.), [(0., 20.), (20., 50.), (50., 100.)]);
        assert_eq!(segments(&[chapter(30.)], 100.), [(0., 30.), (30., 100.)]);
        assert_eq!([10., 30., 60.].map(|t| part(t, (20., 40.))), [0., 0.5, 1.]);
        assert_eq!(part(1., (0., 0.)), 0.);
    }

    #[test]
    fn relogio_quadro_e_pessoas() {
        assert_eq!(clock(492.9, false), "08:12");
        assert_eq!(clock(3723., true), "1:02:03");
        assert_eq!(frame_label(95.345, Some(24000. / 1001.)), "01:35,345  quadro 2.286");
        let st = |peers, down_bps| Stats { downloaded: 0, uploaded: 0, total: 1, peers, down_bps };
        assert_eq!(peers_line(&st(3, 1_200_000)), "3 pessoas enviando, 1,2 MB por segundo");
        assert_eq!(peers_line(&st(1, 0)), "1 pessoa enviando, 0,0 MB por segundo");
    }

    #[test]
    fn o_relogio_fica_no_destino_ate_o_mpv_chegar() {
        let ms = Duration::from_millis;
        assert!(!reached(Some(10.), 100., ms(100)));
        assert!(!reached(None, 100., ms(100)));
        assert!(reached(Some(100.1), 100., ms(100)));
        // pulo para trás: o tempo antigo ainda é maior que o destino
        assert!(!reached(Some(100.), 90., ms(100)));
        assert!(reached(Some(10.), 100., ms(2000)));
    }
}
