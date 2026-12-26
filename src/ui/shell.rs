use gpui::{
    Anchor, AnyElement, App, Context, Div, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, Rems, SharedString, Stateful,
    WeakEntity, Window, WindowControlArea, div, img, linear_color_stop, linear_gradient, prelude::*, px, rems,
    transparent_black, white,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    oklch,
    popover::{Popover, PopoverState},
};

use super::{
    art::{Kind, Request},
    icon, shape,
    theme::{self, Cor, Fundo, Paleta, Prefs},
};
use crate::{
    anilist::{Entry, Status},
    app::{Nagare, Screen, Shared},
    session::Account,
};

const ROUNDED: &str = "Rounded Mplus 1c";

pub struct History<T> {
    current: T,
    past: Vec<T>,
}

impl<T> History<T> {
    pub fn new(first: T) -> History<T> {
        History { current: first, past: Vec::new() }
    }

    pub fn current(&self) -> &T {
        &self.current
    }

    pub fn go(&mut self, next: T) {
        self.past.push(std::mem::replace(&mut self.current, next));
        // cada tela guardada segura as entidades dela
        if self.past.len() > 50 {
            self.past.remove(0);
        }
    }

    pub fn can_back(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn back(&mut self) -> bool {
        let previous = self.past.pop();
        let moved = previous.is_some();
        if let Some(previous) = previous {
            self.current = previous;
        }
        moved
    }
}

pub fn saved_window(saved: Option<&str>, monitors: &[(f32, f32)]) -> (f32, f32, bool) {
    let parse = || {
        let mut parts = saved?.split(' ');
        let (w, h) = (parts.next()?.parse::<f32>().ok()?, parts.next()?.parse::<f32>().ok()?);
        let maximized = parts.next()? == "1";
        let fits = w >= 960. && h >= 620. && monitors.iter().any(|m| w <= m.0 && h <= m.1);
        fits.then_some((w, h, maximized))
    };
    parse().unwrap_or((1280., 800., false))
}

pub fn window_buttons(window: &Window, cx: &App) -> Div {
    let p = Paleta::get(cx);
    let restore = if window.is_maximized() { "copy" } else { "square" };
    let buttons = [
        ("minimizar", "minus", WindowControlArea::Min, p.cartao, p.texto),
        ("maximizar", restore, WindowControlArea::Max, p.cartao, p.texto),
        ("fechar", "x", WindowControlArea::Close, oklch(0.58, 0.2, 25.), white()),
    ];
    div().flex().flex_shrink_0().self_stretch().ml(rems(0.25)).children(buttons.map(|(id, name, area, bg, fg)| {
        div()
            .id(id)
            .occlude()
            .window_control_area(area)
            .w(rems(2.75))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.suave)
            .hover(|d| d.bg(bg).text_color(fg))
            .child(icon(name).size(rems(0.9375)))
    }))
}

pub fn drag_area() -> Div {
    div().absolute().inset_0().window_control_area(WindowControlArea::Drag)
}

fn over_drag(child: impl IntoElement) -> Div {
    div().occlude().flex_shrink_0().child(child)
}

pub(crate) fn popup(width: Rems, cx: &App) -> Div {
    let p = Paleta::get(cx);
    shape::surface(rems(1.25), p.cartao, p.linha, None)
        .mt(rems(0.5))
        .w(width)
        .p(rems(0.5))
        .rounded(rems(1.6))
        .shadow_2xl()
        .text_color(p.texto)
}

pub(crate) fn arrows(content: Div, container: FocusHandle) -> Div {
    content.on_key_down(move |e: &KeyDownEvent, window, cx| {
        let forward = match e.keystroke.key.as_str() {
            "down" | "right" => true,
            "up" | "left" => false,
            _ => return,
        };
        cx.stop_propagation();
        if forward { window.focus_next(cx) } else { window.focus_prev(cx) }
        if !container.contains_focused(window, cx) {
            if forward { window.focus_prev(cx) } else { window.focus_next(cx) }
        }
    })
}

pub(crate) fn item(id: impl Into<gpui::ElementId>, radius: Rems, cx: &App) -> Stateful<Div> {
    let ring = Paleta::get(cx).texto;
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .rounded(radius)
        .border_2()
        .border_color(transparent_black())
        .focus_visible(move |d| d.border_color(ring))
}

pub fn avatar(shared: &Shared, name: Option<&str>, url: Option<&str>, size: Rems, window: &mut Window, cx: &mut App) -> Div {
    let side = f32::from(size.to_pixels(window.rem_size()));
    let image = url.and_then(|url| {
        let request = Request { url: url.into(), kind: Kind::Cover, width: side, height: side, radius: 0. };
        shared.art.update(cx, |art, cx| art.get(request, window, cx))
    });
    let base = div().flex_shrink_0().size(size).flex().items_center().justify_center().rounded_full().overflow_hidden();
    match image {
        Some(image) => base.child(img(image).size_full().rounded_full()),
        None => base
            .bg(linear_gradient(140., linear_color_stop(oklch(0.78, 0.12, 20.), 0.), linear_color_stop(oklch(0.62, 0.15, 320.), 1.)))
            .text_color(white())
            .font_family(ROUNDED)
            .font_weight(FontWeight::EXTRA_BOLD)
            .map(|d| match name.and_then(|n| n.chars().next()) {
                Some(initial) => d.child(initial.to_lowercase().to_string()),
                None => d.child(icon("user")),
            }),
    }
}

struct CardData {
    status: Status,
    count: usize,
    covers: Vec<String>,
}

fn cards(entries: &[Entry]) -> [CardData; 6] {
    Status::ALL.map(|status| {
        let mut list: Vec<&Entry> = entries.iter().filter(|e| e.list.status == status).collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        let covers = list.iter().take(3).map(|e| e.anime.cover_medium.clone()).collect();
        CardData { status, count: list.len(), covers }
    })
}

fn plural(n: usize) -> String {
    format!("{n} {}", if n == 1 { "anime" } else { "animes" })
}

fn cards_popover(
    shared: Shared,
    root: WeakEntity<Nagare>,
    popover: &mut PopoverState,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let p = Paleta::get(cx);
    let container = popover.focus_handle(cx);
    let data = shared.session.read(cx).data().map(|d| (cards(&d.entries), d.entries.len()));
    let Some((list, total)) = data else {
        let (phrase, action) = match &shared.session.read(cx).account {
            Account::Loading => ("Carregando sua lista...".into(), None),
            Account::Failed(msg) => (msg.clone(), Some("Tentar de novo")),
            _ => (SharedString::from("Entre com o AniList para ver sua lista aqui."), Some("Entrar com o AniList")),
        };
        let failed = matches!(shared.session.read(cx).account, Account::Failed(_));
        let button = action.map(|label| {
            shape::primary("cartoes-acao", cx).label(label).on_click(cx.listener(move |popover, _, window, cx| {
                popover.dismiss(window, cx);
                if failed {
                    shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
                } else {
                    let _ = root.update(cx, |root, cx| root.open_settings(window, cx));
                }
            }))
        });
        return popup(rems(20.), cx)
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .p(rems(1.25))
            .child(phrase)
            .children(button)
            .into_any_element();
    };
    let rem = f32::from(window.rem_size());
    let tiles: Vec<_> = list
        .into_iter()
        .enumerate()
        .map(|(i, card)| {
            let image = card.covers.last().cloned().and_then(|url| {
                let kind = Kind::Card { covers: card.covers.clone() };
                let request = Request { url, kind, width: 15. * rem, height: 7.5 * rem, radius: 0.75 * rem };
                shared.art.update(cx, |art, cx| art.get(request, window, cx))
            });
            let (root, status) = (root.clone(), card.status);
            item(("cartao", i), rems(1.14), cx)
                .relative()
                .w(rems(15.))
                .h(rems(7.5))
                .on_click(cx.listener(move |popover, _, window, cx| {
                    popover.dismiss(window, cx);
                    let _ = root.update(cx, |root, cx| root.open_library(Some(status), window, cx));
                }))
                // cobre a borda de foco: senão a imagem encolhe pra caber
                .child(match image {
                    Some(image) => img(image).absolute().inset(px(-2.)).into_any_element(),
                    None => shape::surface(rems(0.75), p.alto, transparent_black(), None).absolute().inset(px(-2.)).into_any_element(),
                })
                .child(
                    shape::surface(rems(0.75), transparent_black(), transparent_black(), Some(white().opacity(0.07)))
                        .absolute()
                        .inset(px(-2.)),
                )
                .child(
                    div()
                        .absolute()
                        .top(rems(0.875))
                        .left(rems(1.))
                        .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.0625)).child(status.label()))
                        .child(div().text_color(white().opacity(0.82)).child(plural(card.count))),
                )
        })
        .collect();
    let all = shape::ghost("ver-todos", cx)
        .label(format!("Ver todos os {}", plural(total)))
        .w_full()
        .text_color(p.texto)
        .on_click(cx.listener(move |popover, _, window, cx| {
            popover.dismiss(window, cx);
            let _ = root.update(cx, |root, cx| root.open_library(None, window, cx));
        }));
    // 3 cartões, 2 vãos, o recuo e a folga do contorno
    arrows(popup(rems(47.2), cx), container)
        .flex()
        .flex_wrap()
        .gap(rems(0.5))
        .children(tiles)
        .child(all)
        .into_any_element()
}

fn appearance_popover(shared: Shared, root: WeakEntity<Nagare>, popover: &mut PopoverState, cx: &mut Context<PopoverState>) -> AnyElement {
    let p = Paleta::get(cx);
    let container = popover.focus_handle(cx);
    let option = |id: (&'static str, usize), label: &'static str, dot: Option<Cor>, next: Prefs, cx: &mut Context<PopoverState>| {
        let selected = next == p.prefs;
        let (color, outline) = if selected { (p.alto, p.acento) } else { (white().opacity(0.05), transparent_black()) };
        let db = shared.db.clone();
        item(id, rems(0.95), cx)
            .flex_1()
            .on_click(move |_, window, cx| {
                theme::apply(next, cx);
                let db = db.clone();
                let saved = cx.background_executor().spawn(async move { next.save(&db) });
                window
                    .spawn(cx, async move |cx| {
                        if let Err(e) = saved.await {
                            let _ = cx.update(|window, cx| super::toast(format!("Não consegui salvar a aparência: {e}"), window, cx));
                        }
                    })
                    .detach();
            })
            .child(
                shape::surface(rems(0.625), color, outline, (!selected).then(|| white().opacity(0.1)))
                    .h(rems(2.75))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(dot.map(|c| div().relative().size(rems(0.875)).rounded_full().bg(c.accent())))
                    .child(div().relative().child(label)),
            )
    };
    let fundos: Vec<_> = Fundo::ALL
        .into_iter()
        .enumerate()
        .map(|(i, fundo)| option(("fundo", i), fundo.label(), None, Prefs { fundo, ..p.prefs }, cx))
        .collect();
    let cores: Vec<_> = Cor::ALL
        .into_iter()
        .enumerate()
        .map(|(i, cor)| option(("cor", i), cor.label(), Some(cor), Prefs { cor, ..p.prefs }, cx))
        .collect();
    let legend = |text| div().text_color(p.suave).font_weight(FontWeight::MEDIUM).child(text);
    let more = shape::ghost("mais-config", cx).icon(icon("settings")).label("Mais configurações").w_full().on_click({
        let root = root.clone();
        cx.listener(move |popover, _, window, cx| {
            popover.dismiss(window, cx);
            let _ = root.update(cx, |root, cx| root.open_settings(window, cx));
        })
    });
    let groups = shape::ghost("grupos", cx).icon(icon("list")).label("Grupos").w_full().on_click(cx.listener(move |popover, _, window, cx| {
        popover.dismiss(window, cx);
        let _ = root.update(cx, |root, cx| root.open_groups(window, cx));
    }));
    arrows(popup(rems(23.), cx), container)
        .p(rems(1.25))
        .flex()
        .flex_col()
        .gap_2()
        .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.25)).child("Aparência"))
        .child(legend("Fundo").mt_2())
        .child(div().flex().gap(rems(0.25)).children(fundos))
        .child(legend("Cor").mt_2())
        .child(div().flex().gap(rems(0.25)).children(cores))
        .child(div().mt_3().pt_2().border_t_1().border_color(p.linha).flex().flex_col().gap_1().child(more).child(groups))
        .into_any_element()
}

fn profile_popover(
    shared: Shared,
    root: WeakEntity<Nagare>,
    popover: &mut PopoverState,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let p = Paleta::get(cx);
    let container = popover.focus_handle(cx);
    let body = arrows(popup(rems(19.), cx), container).p(rems(1.25)).flex().flex_col().gap_4();
    let profile = shared.session.read(cx).data().map(|d| {
        let s = &d.viewer.statistics.anime;
        let mean = if s.mean_score > 0.0 { super::library::decimal(s.mean_score / 10.0) } else { "sem".into() };
        let numbers = [
            (s.count.to_string(), "animes"),
            (((s.minutes_watched + 720) / 1440).to_string(), "dias vendo"),
            (mean, "nota média"),
        ];
        (d.viewer.name.clone(), d.viewer.avatar.as_ref().and_then(|a| a.medium.clone()), numbers)
    });
    let Some((name, url, numbers)) = profile else {
        let (phrase, failed) = match &shared.session.read(cx).account {
            Account::Loading => (Some(SharedString::from("Conferindo a conta...")), false),
            Account::Failed(msg) => (Some(msg.clone()), true),
            _ => (None, false),
        };
        let enter = (!matches!(shared.session.read(cx).account, Account::Loading)).then(|| {
            let label = if failed { "Tentar de novo" } else { "Entrar com o AniList" };
            shape::primary("perfil-acao", cx).label(label).w_full().on_click(cx.listener(move |popover, _, window, cx| {
                popover.dismiss(window, cx);
                if failed {
                    shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
                } else {
                    let _ = root.update(cx, |root, cx| root.open_settings(window, cx));
                }
            }))
        });
        return body.children(phrase).children(enter).into_any_element();
    };
    let face = avatar(&shared, Some(&name), url.as_deref(), rems(3.), window, cx).text_size(rems(1.375));
    let stats = div().flex().children(numbers.into_iter().enumerate().map(|(i, (value, label))| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .when(i > 0, |d| d.border_l_1().border_color(p.linha))
            .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.25)).child(value))
            .child(div().text_size(rems(0.8125)).text_color(p.suave).child(label))
    }));
    let sign_out = shape::button("sair-anilist", cx).icon(icon("log-out")).label("Sair do AniList").w_full().on_click(cx.listener(
        move |popover, _, window, cx| {
            popover.dismiss(window, cx);
            shared.session.update(cx, |s, cx| s.sign_out(&shared, window, cx));
        },
    ));
    body.child(
        div().flex().items_center().gap(rems(0.875)).child(face).child(
            div()
                .flex()
                .flex_col()
                .child(div().font_weight(FontWeight::BOLD).child(name))
                .child(div().text_size(rems(0.875)).text_color(p.suave).child("Conectado ao AniList")),
        ),
    )
    .child(stats)
    .child(sign_out)
    .into_any_element()
}

impl Nagare {
    pub(crate) fn render_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let screen = self.history.current();
        let (home, library) = (matches!(screen, Screen::Home), matches!(screen, Screen::Library(_)));
        // o id muda a cada troca de tela: popover aberto fecha
        let nav = self.nav;
        let (shared, root) = (self.shared.clone(), cx.weak_entity());

        let logo = div()
            .id("marca")
            .flex()
            .items_center()
            .gap(rems(0.625))
            .mr(rems(0.25))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx)))
            .child(
                shape::surface(rems(0.5), p.acento, transparent_black(), None)
                    .size(rems(2.125))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(ROUNDED)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_size(rems(1.1875))
                    .text_color(p.escuro)
                    .child(div().relative().child("流")),
            )
            .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.125)).child("Nagare"));

        let back = shape::icon_button("voltar", "chevron-left", cx)
            .accessibility_label("Voltar")
            .when(!self.history.can_back(), |b| b.opacity(0.35))
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));

        let start = shape::tab("inicio", home, cx)
            .icon(icon("house"))
            .label("Início")
            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx)));
        let list = Popover::new(("cartoes", nav))
            .appearance(false)
            .trigger(shape::tab("minha-lista", library, cx).icon(icon("library-big")).label("Minha lista").child(icon("chevron-down")))
            .on_open_change({
                let shared = shared.clone();
                move |open, window, cx| {
                    if *open {
                        shared.session.update(cx, |s, cx| s.refresh_if_stale(&shared, window, cx));
                    }
                }
            })
            .content({
                let (shared, root) = (shared.clone(), root.clone());
                move |popover, window, cx| cards_popover(shared.clone(), root.clone(), popover, window, cx)
            });

        let rem = window.rem_size();
        let search = div()
            .id("abre-busca")
            .tab_index(0)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(rems(0.625))
            .h(rems(2.25))
            .w_full()
            .px(rems(0.875))
            .rounded(px(999.))
            .bg(p.cartao)
            .border_1()
            .border_color(p.contorno)
            .text_color(p.suave)
            .hover(|d| d.bg(p.alto))
            .focus_visible(|d| d.border_color(p.texto))
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
            .child(icon("search").size(rems(1.125)))
            .child(div().flex_1().min_w_0().truncate().child("Buscar anime"))
            .child(div().flex_shrink_0().text_size(rems(0.8125)).child("Ctrl K"));
        // é ela que cede espaço na janela estreita
        let search = div().occlude().min_w_0().w((rem * 25.).min(window.viewport_size().width * 0.28)).child(search);

        let settings = Popover::new(("aparencia", nav))
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(shape::icon_button("config", "settings-2", cx).accessibility_label("Configurações"))
            .content({
                let (shared, root) = (shared.clone(), root.clone());
                move |popover, _, cx| appearance_popover(shared.clone(), root.clone(), popover, cx)
            });

        let viewer = shared.session.read(cx).data().map(|d| (d.viewer.name.clone(), d.viewer.avatar.as_ref().and_then(|a| a.medium.clone())));
        let (name, url) = viewer.map_or((None, None), |(n, u)| (Some(n), u));
        let face = avatar(&shared, name.as_deref(), url.as_deref(), rems(2.25), window, cx);
        let profile = Popover::new(("perfil", nav))
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("avatar").ghost().rounded(px(999.)).size(rems(2.25)).p_0().accessibility_label("Seu perfil").child(face),
            )
            .content(move |popover, window, cx| profile_popover(shared.clone(), root.clone(), popover, window, cx));

        div()
            .relative()
            .flex_none()
            .h(rems(3.5))
            .flex()
            .items_center()
            .gap(rems(0.5))
            .pl(rems(1.))
            .pr(rems(0.5))
            .child(drag_area())
            .child(over_drag(logo))
            .child(over_drag(back))
            .child(over_drag(start))
            .child(over_drag(list))
            .child(div().flex_1())
            .child(search)
            .child(div().flex_1())
            .child(over_drag(settings))
            .child(over_drag(profile))
            .child(window_buttons(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anilist::ListEntry;
    use crate::meta::Anime;

    #[test]
    fn voltar_segue_o_historico() {
        let mut h = History::new(0);
        assert!(!h.can_back() && !h.back());
        h.go(1);
        h.go(2);
        assert_eq!((*h.current(), h.can_back()), (2, true));
        assert!(h.back());
        assert_eq!(*h.current(), 1);
        assert!(h.back());
        assert_eq!((*h.current(), h.can_back()), (0, false));
        for i in 0..80 {
            h.go(i);
        }
        assert_eq!(h.past.len(), 50);
    }

    #[test]
    fn janela_salva_so_vale_se_couber_num_monitor() {
        let monitors = [(1920., 1080.), (2560., 1440.)];
        assert_eq!(saved_window(Some("2000 1200 1"), &monitors), (2000., 1200., true));
        assert_eq!(saved_window(Some("1100 700 0"), &monitors), (1100., 700., false));
        for bad in [None, Some(""), Some("3000 700 0"), Some("100 100 0"), Some("x 700 0"), Some("1100 700")] {
            assert_eq!(saved_window(bad, &monitors), (1280., 800., false), "{bad:?}");
        }
        assert_eq!(saved_window(Some("1100 700 0"), &[]), (1280., 800., false));
    }

    #[test]
    fn cartoes_contam_e_pegam_as_tres_mais_recentes() {
        let entry = |status, updated_at: i64| Entry {
            anime: Anime { cover_medium: updated_at.to_string(), ..Default::default() },
            list: ListEntry { status, progress: 0, score: None },
            updated_at,
            ..Default::default()
        };
        let entries: Vec<_> = [1, 4, 2, 3].map(|t| entry(Status::Paused, t)).into_iter().chain([entry(Status::Current, 9)]).collect();
        let all = cards(&entries);
        let paused = &all[3];
        assert_eq!((paused.status, paused.count), (Status::Paused, 4));
        assert_eq!(paused.covers, ["4", "3", "2"]);
        assert_eq!((all[0].count, all[1].count), (1, 0));
    }
}
