use std::{ops::Range, rc::Rc};

use chrono::Local;
use gpui::{
    Anchor, AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, Pixels,
    ScrollHandle, SharedString, Size, Subscription, WeakEntity, Window, deferred, div, point, prelude::*, px, rems, size,
    transparent_black, white,
};
use gpui_component::{
    Side,
    button::Button,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    popover::Popover,
    scroll::Scrollbar,
    slider::{Slider, SliderEvent, SliderState},
    tooltip::Tooltip,
    v_virtual_list, VirtualListScrollHandle,
};

use super::{
    art,
    filters::{self, Filters, Options, Order, country_label, format_label, status_label},
    icon, progress_bar, shape,
    shell::{arrows, item, popup},
    theme::{self, Paleta},
};
use crate::{
    anilist::{self, Entry, Status},
    app::{Nagare, Shared},
    date,
    session::Account,
};

const ROUNDED: &str = "Rounded Mplus 1c";
const TABS: usize = Status::ALL.len() + 1;

/// Uma casa decimal, com vírgula.
pub(crate) fn decimal(n: f64) -> String {
    format!("{n:.1}").replace('.', ",")
}

pub(crate) fn grid(width: f32, min: f32, gap: f32) -> (usize, f32) {
    let columns = (((width + gap) / (min + gap)) as usize).max(1);
    (columns, (width - gap * (columns - 1) as f32) / columns as f32)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    genres: bool,
    format: bool,
    year: bool,
}

fn columns(panel: f32) -> Columns {
    Columns { genres: panel > 100., format: panel > 76., year: panel > 64. }
}

pub(crate) fn footer<Tz: chrono::TimeZone>(e: &Entry, now: i64, tz: &Tz) -> (String, Option<String>) {
    let (a, seen) = (&e.anime, e.list.progress);
    let premiere = a.start.filter(|_| a.upcoming).and_then(|d| date::premiere(d.year, d.month, d.day));
    let left = match (premiere, a.episodes) {
        (Some(day), _) => format!("Estreia {day}"),
        (None, Some(total)) if seen > 0 => format!("{seen} de {total}"),
        (None, None) if seen > 0 => format!("{seen} vistos"),
        (None, Some(1)) => "1 episódio".into(),
        (None, Some(total)) => format!("{total} episódios"),
        (None, None) => "Sem data".into(),
    };
    let watching = e.list.status == Status::Current;
    let behind = a.aired(seen, now).saturating_sub(seen);
    let next = a.next_airing.filter(|n| n.airing_at > now && watching && behind == 0);
    let right = next
        .and_then(|n| Some(format!("Ep {} em {}", n.episode, date::day(n.airing_at, tz)?.get(..5)?)))
        .or_else(|| (watching && behind > 0).then(|| format!("{behind} para ver")))
        .or_else(|| e.list.score.map(|s| format!("Nota {}", decimal(s))));
    (left, right)
}

fn date_column(order: Order) -> (Order, &'static str) {
    match order {
        Order::Added => (order, "Adicionado"),
        Order::Started => (order, "Início"),
        Order::Completed => (order, "Conclusão"),
        Order::Release => (order, "Lançamento"),
        _ => (Order::Updated, "Atualizado"),
    }
}

fn date_cell<Tz: chrono::TimeZone>(e: &Entry, order: Order, tz: &Tz) -> Option<String> {
    let fuzzy = |d: Option<crate::meta::FuzzyDate>| d.and_then(|d| date::premiere(d.year, d.month, d.day));
    let unix = |t: i64| (t > 0).then(|| date::day(t, tz)).flatten();
    match date_column(order).0 {
        Order::Added => unix(e.added_at),
        Order::Started => fuzzy(e.started),
        Order::Completed => fuzzy(e.completed),
        Order::Release => fuzzy(e.anime.start),
        _ => unix(e.updated_at),
    }
}

#[derive(Clone)]
enum Row {
    Space,
    Title(SharedString, usize),
    Head,
    Line(usize),
    Cards(Vec<usize>),
    End,
}

#[derive(Clone, Copy)]
struct Metrics {
    columns: Columns,
    card: f32,
    rem: f32,
}

type Label = fn(&str) -> &str;
type Set = fn(&mut Filters, Option<String>);

pub struct LibraryView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    tab: usize,
    covers: bool,
    order: Order,
    filters: Filters,
    name: Entity<InputState>,
    tag_search: Entity<InputState>,
    year: Entity<SliderState>,
    options: Rc<Options>,
    counts: [usize; TABS],
    groups: Vec<(Status, Vec<usize>)>,
    rows: Vec<Row>,
    tab_focus: [FocusHandle; TABS],
    scroll: VirtualListScrollHandle,
    tag_scroll: ScrollHandle,
    _subs: [Subscription; 5],
}

fn status_of(tab: usize) -> Option<Status> {
    tab.checked_sub(1).map(|i| Status::ALL[i])
}

impl LibraryView {
    pub fn new(
        shared: Shared,
        root: WeakEntity<Nagare>,
        status: Option<Status>,
        genre: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Filtrar pelo nome"));
        let tag_search = cx.new(|cx| InputState::new(window, cx).placeholder("Procurar gênero ou tag"));
        let year = cx.new(|_| SliderState::new());
        let _subs = [
            // notas novas só mudam a posição de alguém nesta ordem
            cx.observe(&shared.imdb, |this, _, cx| {
                if this.order == Order::Imdb {
                    this.changed(cx);
                }
            }),
            cx.observe(&shared.session, |this, _, cx| {
                this.refresh(cx);
                cx.notify();
            }),
            cx.subscribe(&name, |this, input, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filters.name = input.read(cx).value().to_string();
                    this.changed(cx);
                }
            }),
            cx.subscribe(&tag_search, |_, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&year, |this, _, ev, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = ev;
                let first = this.options.years.map_or(0, |y| y.0);
                let year = value.end().round() as i32;
                this.filters.year = (year >= first).then_some(year);
                this.changed(cx);
            }),
        ];
        let tab = status.and_then(|s| Status::ALL.iter().position(|x| *x == s)).map_or(0, |i| i + 1);
        let covers = shared.db.setting("modo").as_deref() != Some("lista");
        let order = Order::from_saved(shared.db.setting("ordem").as_deref());
        let mut view = LibraryView {
            shared,
            root,
            tab,
            covers,
            order,
            filters: Filters { genres: genre.into_iter().collect(), ..Default::default() },
            name,
            tag_search,
            year,
            options: Rc::default(),
            counts: [0; TABS],
            groups: Vec::new(),
            rows: Vec::new(),
            tab_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            scroll: VirtualListScrollHandle::new(),
            tag_scroll: ScrollHandle::new(),
            _subs,
        };
        view.refresh(cx);
        view
    }

    pub fn status(&self) -> Option<Status> {
        status_of(self.tab)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let session = self.shared.session.clone();
        let entries = session.read(cx).data().map_or(&[][..], |d| &d.entries);
        let years = self.options.years;
        self.options = Rc::new(filters::options(entries));
        self.counts = std::array::from_fn(|tab| entries.iter().filter(|e| status_of(tab).is_none_or(|s| e.list.status == s)).count());
        self.groups = filters::groups(entries, status_of(self.tab), &self.filters, self.order, self.shared.imdb.read(cx).data());
        if self.options.years != years {
            self.reset_year(cx);
        }
    }

    fn reset_year(&mut self, cx: &mut Context<Self>) {
        let Some((first, last)) = self.options.years else { return };
        // um passo antes do primeiro ano é "qualquer ano"
        let value = self.filters.year.unwrap_or(first - 1) as f32;
        self.year.update(cx, |s, cx| {
            *s = SliderState::new().min((first - 1) as f32).max(last as f32).step(1.).default_value(value);
            cx.notify();
        });
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        cx.notify();
    }

    fn select_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if tab != self.tab {
            self.tab = tab;
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.changed(cx);
        }
    }

    fn remember(&self, key: &'static str, value: &'static str, cx: &mut Context<Self>) {
        let db = self.shared.db.clone();
        // shortcut: falha ao gravar só perde a preferência na próxima abertura
        cx.background_executor().spawn(async move { drop(db.set_setting(key, value)) }).detach();
    }

    fn set_covers(&mut self, covers: bool, cx: &mut Context<Self>) {
        self.covers = covers;
        self.remember("modo", if covers { "capas" } else { "lista" }, cx);
        cx.notify();
    }

    fn set_order(&mut self, order: Order, cx: &mut Context<Self>) {
        self.order = order;
        self.remember("ordem", order.label(), cx);
        self.changed(cx);
    }

    fn toggle_genre(&mut self, genre: &str, cx: &mut Context<Self>) {
        match self.filters.genres.iter().position(|g| g == genre) {
            Some(i) => drop(self.filters.genres.remove(i)),
            None => self.filters.genres.push(genre.to_string()),
        }
        self.changed(cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filters = Filters::default();
        self.name.update(cx, |i, cx| i.set_value("", window, cx));
        self.reset_year(cx);
        self.changed(cx);
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        self.shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
    }

    /// Pelo id: a lista pode ter mudado de ordem entre o desenho e o clique.
    fn find<'a>(&self, id: i64, cx: &'a App) -> Option<&'a Entry> {
        self.shared.session.read(cx).data()?.entries.iter().find(|e| e.anime.id == id)
    }

    fn open(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anime) = self.find(id, cx).map(|e| e.anime.clone()) else { return };
        let _ = self.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
    }

    fn mark_next(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.find(id, cx) else { return };
        let (anime, before) = (e.anime.clone(), e.list);
        let change = anilist::mark(Some(before), before.progress + 1, anime.episodes);
        let shared = self.shared.clone();
        self.shared.session.update(cx, |s, cx| s.save(&shared, anime, Some(before), change, window, cx));
    }

    fn tabs(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let buttons = (0..TABS).map(|tab| {
            let label = status_of(tab).map_or("Todos", Status::label);
            let current = tab == self.tab;
            item(("aba", tab), rems(99.), cx)
                .track_focus(&self.tab_focus[tab])
                .h(rems(2.25))
                .px(rems(if narrow { 0.4375 } else { 0.8125 }))
                .flex()
                .items_center()
                .gap(rems(0.375))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if current { p.texto } else { p.suave })
                .when(current, |d| d.bg(p.alto))
                .hover(|d| d.text_color(p.texto))
                .on_click(cx.listener(move |this, _, _, cx| this.select_tab(tab, cx)))
                .child(label)
                .child(div().font_weight(FontWeight::NORMAL).opacity(0.75).child(self.counts[tab].to_string()))
        });
        group(p)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let step = match e.keystroke.key.as_str() {
                    "right" => 1,
                    "left" => TABS - 1,
                    _ => return,
                };
                cx.stop_propagation();
                let tab = (this.tab + step) % TABS;
                this.select_tab(tab, cx);
                this.tab_focus[tab].focus(window, cx);
            }))
            .children(buttons.collect::<Vec<_>>())
    }

    fn modes(&self, labels: bool, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let buttons = [(true, "layout-grid", "Capas"), (false, "list", "Lista")].map(|(covers, name, label)| {
            let current = covers == self.covers;
            item(("modo", usize::from(covers)), rems(99.), cx)
                .h(rems(2.25))
                .px(rems(0.8125))
                .flex()
                .items_center()
                .gap(rems(0.375))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if current { p.texto } else { p.suave })
                .when(current, |d| d.bg(p.alto))
                .hover(|d| d.text_color(p.texto))
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.set_covers(covers, cx)))
                .child(icon(name).size(rems(1.125)))
                .when(labels, |d| d.child(label))
        });
        group(p).children(buttons)
    }

    fn choice(&self, name: &'static str, value: Option<&String>, options: &[(String, usize)], label: Label, set: Set, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let selected = value.cloned();
        let shown = value.map(|v| SharedString::from(label(v).to_string()));
        let options = options.to_vec();
        chip(name, name, shown, cx)
            .dropdown_menu(move |menu, window, _| {
                let all = std::iter::once((None, None)).chain(options.iter().map(|(v, n)| (Some(v.clone()), Some(*n))));
                all.fold(menu_shape(menu, window), |menu, (value, count)| {
                    let (view, checked) = (view.clone(), value == selected);
                    let text = value.as_deref().map_or("Qualquer".to_string(), |v| label(v).to_string());
                    menu.item(menu_item(text, count).checked(checked).on_click(move |_, _, cx| {
                        let value = value.clone();
                        let _ = view.update(cx, |this, cx| {
                            set(&mut this.filters, value);
                            this.changed(cx);
                        });
                    }))
                })
            })
            .into_any_element()
    }

    fn genre_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.filters.genres.first().map(|first| match self.filters.genres.len() {
            1 => first.clone().into(),
            n => SharedString::from(format!("{first} e mais {}", n - 1)),
        });
        let view = cx.weak_entity();
        let search = self.tag_search.clone();
        Popover::new("generos")
            .appearance(false)
            .trigger(chip("generos", "Gêneros e tags", shown, cx))
            .on_open_change(move |open, window, cx| {
                if *open {
                    let search = search.clone();
                    window.defer(cx, move |window, cx| search.update(cx, |s, cx| s.focus(window, cx)));
                }
            })
            .content(move |popover, window, cx| {
                let p = Paleta::get(cx);
                let Some(entity) = view.upgrade() else { return div().into_any_element() };
                let this = entity.read(cx);
                let (options, chosen, input, scroll) =
                    (this.options.clone(), this.filters.genres.clone(), this.tag_search.clone(), this.tag_scroll.clone());
                let query = filters::fold(input.read(cx).value().trim());
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                let mut index = 0usize;
                let mut sections: Vec<AnyElement> = Vec::new();
                for (title, list) in [("Gêneros", &options.genres), ("Tags do AniList", &options.tags)] {
                    sections.push(div().px(rems(0.75)).pt(rems(0.625)).pb(rems(0.25)).text_size(rems(0.875)).text_color(p.suave).child(title).into_any_element());
                    for (name, n) in list.iter().filter(|(name, _)| filters::fold(name).contains(&query)) {
                        let (view, value, on) = (view.clone(), name.clone(), chosen.contains(name));
                        index += 1;
                        sections.push(
                            item(("genero", index), rems(0.95), cx)
                                .flex_shrink_0()
                                .h(rems(2.25))
                                .px(rems(0.75))
                                .flex()
                                .items_center()
                                .gap(rems(0.625))
                                .font_weight(FontWeight::SEMIBOLD)
                                .hover(|d| d.bg(p.alto))
                                .focus_visible(|d| d.bg(p.alto))
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| this.toggle_genre(&value, cx));
                                })
                                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                .child(div().text_size(rems(0.875)).text_color(p.suave).child(n.to_string()))
                                .child(div().w(rems(1.0625)).when(on, |d| d.child(icon("check").size(rems(1.0625)).text_color(p.acento))))
                                .into_any_element(),
                        );
                    }
                }
                let height = (window.rem_size() * 24.).min(window.viewport_size().height * 0.55);
                arrows(popup(rems(20.), cx), popover.focus_handle(cx))
                    .p_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .m(rems(0.625))
                            .mb(rems(0.375))
                            .rounded(px(999.))
                            .bg(p.alto)
                            .border_1()
                            .border_color(if focused { p.acento } else { transparent_black() })
                            .child(Input::new(&input).appearance(false).text_size(rems(1.)).px(rems(1.))),
                    )
                    .child(
                        div()
                            .id("generos-lista")
                            .max_h(height)
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .flex()
                            .flex_col()
                            .px(rems(0.375))
                            .pb(rems(0.375))
                            .children(sections),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    fn year_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.filters.year.map(|y| SharedString::from(y.to_string()));
        let view = cx.weak_entity();
        Popover::new("ano")
            .appearance(false)
            .trigger(chip("ano", "Ano", shown, cx))
            .content(move |_, _, cx| {
                let Some(entity) = view.upgrade() else { return div().into_any_element() };
                let (year, slider) = {
                    let this = entity.read(cx);
                    (this.filters.year, this.year.clone())
                };
                popup(rems(19.), cx)
                    .px(rems(1.125))
                    .py(rems(1.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Lançado em")
                            .child(year.map_or("qualquer ano".to_string(), |y| y.to_string())),
                    )
                    .child(Slider::new(&slider).accessibility_label("Ano de lançamento"))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn toolbar(&self, panel: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let f = self.filters.clone();
        let options = self.options.clone();
        let focused = self.name.read(cx).focus_handle(cx).is_focused(window);
        let view = cx.weak_entity();
        let current = self.order;
        // na janela estreita, cada linha do topo ainda cabe inteira
        let narrow = panel <= 76.;
        let order = shape::chip("ordem", false, cx)
            .icon(icon("arrow-down-wide-narrow"))
            .child(div().flex().gap_1().child("Ordenar:").child(bold(current.label(), p)))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                Order::ALL.into_iter().fold(menu_shape(menu, window), |menu, order| {
                    let view = view.clone();
                    menu.item(menu_item(order.label().to_string(), None).checked(order == current).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.set_order(order, cx));
                    }))
                })
            });
        let first = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(rems(0.5))
            .child(self.tabs(narrow, cx))
            .child(div().flex_1())
            .child(
                shape::icon_button("atualizar", "rotate-cw", cx)
                    .accessibility_label("Atualizar")
                    .tooltip("Atualizar")
                    .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
            )
            .child(self.modes(!narrow, cx));
        let second = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(rems(0.5))
            .child(
                div()
                    .w(rems(if narrow { 12. } else { 14. }))
                    .h(rems(2.25))
                    .flex()
                    .items_center()
                    .rounded(px(999.))
                    .bg(p.cartao)
                    .border_1()
                    .border_color(if focused { p.acento } else { p.contorno })
                    .child(Input::new(&self.name).appearance(false).text_size(rems(1.)).px(rems(1.))),
            )
            .child(self.choice("Formato", f.format.as_ref(), &options.formats, format_label, |f, v| f.format = v, cx))
            .child(self.choice("Situação", f.status.as_ref(), &options.statuses, status_label, |f, v| f.status = v, cx))
            .child(self.genre_chip(cx))
            .child(self.choice("País", f.country.as_ref(), &options.countries, country_label, |f, v| f.country = v, cx))
            .child(self.year_chip(cx))
            .when(f.active(), |d| {
                d.child(shape::ghost("limpar", cx).label("Limpar filtros").on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))))
            })
            .child(div().ml_auto().child(order));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(rems(0.75))
            .pt(rems(1.25))
            .pb(rems(0.875))
            .px(rems(1.5))
            .border_b_1()
            .border_color(p.linha)
            .child(first)
            .child(second)
    }

    fn empty(&self, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let filtered = self.filters.active();
        let (title, text) = if filtered {
            ("Nenhum anime com esses filtros".to_string(), "Tire um filtro ou procure no AniList inteiro.")
        } else {
            let tab = self.status().map_or("Todos", Status::label);
            (format!("Nenhum anime em {tab}"), "Mude o status de um anime para ele aparecer aqui.")
        };
        let name = self.filters.name.trim().to_string();
        message_box(title, text.into(), p).when(filtered, |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(shape::button("limpar-vazio", cx).label("Limpar filtros").on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))))
                    .when(!name.is_empty(), |d| {
                        d.child(shape::ghost("buscar-nome", cx).label(format!("Buscar “{name}” no AniList")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                let name = name.clone();
                                let _ = this.root.update(cx, |root, cx| root.open_search_for(name, window, cx));
                            },
                        )))
                    }),
            )
        })
    }

    fn build_rows(&self, per_row: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        for (status, list) in &self.groups {
            if self.tab == 0 {
                rows.push(Row::Title(status.label().into(), list.len()));
            } else if self.filters.active() {
                let noun = if list.len() == 1 { "anime" } else { "animes" };
                rows.push(Row::Title(format!("{} {noun}", list.len()).into(), 0));
            } else {
                rows.push(Row::Space);
            }
            if self.covers {
                rows.extend(list.chunks(per_row).map(|c| Row::Cards(c.to_vec())));
            } else {
                rows.push(Row::Head);
                rows.extend(list.iter().map(|&i| Row::Line(i)));
            }
        }
        rows.push(Row::End);
        rows
    }

    fn render_rows(&mut self, range: Range<usize>, metrics: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows: Vec<Row> = self.rows.get(range).unwrap_or_default().to_vec();
        rows.into_iter()
            .map(|row| {
                let base = div().w_full().h(height(&row, metrics)).px(rems(1.5));
                match row {
                    Row::Space | Row::End => base,
                    Row::Title(label, count) => {
                        let p = Paleta::get(cx);
                        base.flex().items_end().pb(rems(0.75)).child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.25)).child(label))
                                .when(count > 0, |d| d.child(div().text_color(p.suave).child(count.to_string()))),
                        )
                    }
                    Row::Head => base.child(self.head(metrics.columns, cx)),
                    Row::Line(i) => base.children(self.line(i, metrics.columns, window, cx)),
                    Row::Cards(list) => {
                        base.flex().items_start().gap(rems(1.)).children(list.into_iter().filter_map(|i| self.card(i, metrics, window, cx)).collect::<Vec<_>>())
                    }
                }
                .into_any_element()
            })
            .collect()
    }

    fn head(&self, columns: Columns, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let current = self.order;
        let plain = |label: &'static str| div().flex_shrink_0().px(rems(0.75)).child(label);
        let sort = |order: Order, label: &'static str, cx: &mut Context<Self>| {
            let on = current == order;
            item(("coluna", order as usize), rems(0.5), cx)
                .h(rems(2.25))
                .flex()
                .items_center()
                .gap(rems(0.25))
                .when(on, |d| d.text_color(p.texto))
                .hover(|d| d.text_color(p.texto))
                .on_click(cx.listener(move |this, _, _, cx| this.set_order(order, cx)))
                .child(label)
                .when(on, |d| d.child(icon(if order == Order::Title { "chevron-up" } else { "chevron-down" }).size(rems(0.875))))
        };
        let cell = |width: f32, child: gpui::Stateful<Div>| div().flex_shrink_0().w(rems(width)).px(rems(0.625)).flex().child(child);
        let (date_order, date_label) = date_column(current);
        div()
            .size_full()
            .flex()
            .items_end()
            .pb(rems(0.125))
            .text_size(rems(0.875))
            .text_color(p.suave)
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().min_w_0().pl(rems(0.25)).flex().child(sort(Order::Title, "Título", cx)))
            .when(columns.genres, |d| d.child(plain("Gêneros").w(gpui::relative(0.19)).h(rems(2.25)).flex().items_center()))
            .when(columns.format, |d| d.child(plain("Formato").w(rems(6.5)).h(rems(2.25)).flex().items_center()))
            .when(columns.year, |d| d.child(plain("Ano").w(rems(5.)).h(rems(2.25)).flex().items_center()))
            .child(cell(5., sort(Order::Imdb, "IMDb", cx)))
            .child(cell(6.5, sort(Order::Score, "Sua nota", cx)))
            .child(cell(15.5, sort(Order::Progress, "Progresso", cx)))
            .child(cell(8.5, sort(date_order, date_label, cx)))
    }

    fn line(&self, i: usize, columns: Columns, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let session = self.shared.session.clone();
        let saving = session.read(cx).saving;
        let e = session.read(cx).data()?.entries.get(i)?;
        let a = &e.anime;
        let (id, seen, total) = (a.id, e.list.progress, a.episodes);
        let aired = a.aired(seen, now);
        let (url, title, color) = (a.cover_medium.clone(), SharedString::from(a.title.clone()), a.color.clone());
        let genres = a.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let format = a.format.as_deref().map(format_label).unwrap_or_default().to_string();
        let year = a.start.and_then(|d| d.year).map(|y| y.to_string()).unwrap_or_default();
        let score = e.list.score.map(decimal);
        let rating = self.shared.imdb.read(cx).data().show(id);
        let date = date_cell(e, self.order, &Local);
        let notes = e.notes.clone().map(SharedString::from);
        let progress = total.map_or(seen.to_string(), |t| format!("{seen} de {t}"));
        let ratio = seen as f32 / total.unwrap_or(aired).max(1) as f32;

        let focus = window.use_keyed_state(("linha", id as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
        let within = focus.contains_focused(window, cx);
        let cover = art::picture(&self.shared.art, &url, theme::tinta(color.as_deref()), rems(2.125), rems(3.04), rems(0.3125), window, cx);
        let plus = (seen < aired).then(|| {
            let next = seen + 1;
            div()
                .id(("mais", id as u64))
                .tab_index(0)
                .size(rems(2.25))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .border_2()
                .border_color(transparent_black())
                .bg(white().opacity(0.1))
                .text_color(p.texto)
                .opacity(if within { 1. } else { 0. })
                .group_hover("linha", |d| d.opacity(1.))
                .focus_visible(|d| d.opacity(1.).border_color(p.texto))
                .hover(|d| d.bg(p.texto).text_color(p.escuro))
                .tooltip(move |window, cx| Tooltip::new(format!("Marcar episódio {next}")).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if !saving {
                        this.mark_next(id, window, cx);
                    }
                }))
                .child(icon("plus").size(rems(1.0625)))
        });
        let text = |width: f32, text: String| div().flex_shrink_0().w(rems(width)).px(rems(0.75)).truncate().child(text);
        Some(
            div()
                .id(("linha", id as u64))
                .group("linha")
                .track_focus(&focus)
                .size_full()
                .flex()
                .items_center()
                .border_t_1()
                .border_color(p.linha)
                .cursor_pointer()
                .text_color(p.suave)
                .when(within, |d| d.bg(p.cartao))
                .hover(|d| d.bg(p.cartao))
                .focus_visible(|d| d.border_1().border_color(p.texto))
                .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(rems(0.375))
                        .flex()
                        .items_center()
                        .gap(rems(0.875))
                        .child(cover)
                        .child(div().min_w_0().line_clamp(2).text_ellipsis().line_height(rems(1.25)).font_weight(FontWeight::SEMIBOLD).text_color(p.texto).child(title))
                        .children(notes.map(|n| balloon(id, n, false, window, cx))),
                )
                .when(columns.genres, |d| d.child(div().flex_shrink_0().w(gpui::relative(0.19)).px(rems(0.75)).truncate().child(genres)))
                .when(columns.format, |d| d.child(text(6.5, format)))
                .when(columns.year, |d| d.child(text(5., year)))
                .child(div().flex_shrink_0().w(rems(5.)).px(rems(0.625)).flex().children(rating.map(|r| shape::imdb(("imdb", id as u64), r, ""))))
                .child(div().flex_shrink_0().w(rems(6.5)).px(rems(0.75)).font_weight(FontWeight::BOLD).text_color(p.texto).children(score))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(rems(15.5))
                        .px(rems(0.75))
                        .flex()
                        .items_center()
                        .gap(rems(0.75))
                        .child(progress_bar(ratio, theme::luz(color.as_deref())).w(rems(5.)))
                        .child(div().w(rems(5.)).child(progress))
                        .children(plus),
                )
                .child(text(8.5, date.unwrap_or_default()))
                .into_any_element(),
        )
    }

    fn card(&self, i: usize, metrics: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let session = self.shared.session.clone();
        let e = session.read(cx).data()?.entries.get(i)?;
        let a = &e.anime;
        let (id, seen) = (a.id, e.list.progress);
        let (url, title, color) = (a.cover.clone(), SharedString::from(a.title.clone()), a.color.clone());
        let ratio = (seen > 0 && e.list.status != Status::Completed)
            .then(|| seen as f32 / a.episodes.unwrap_or_else(|| a.aired(seen, now)).max(1) as f32);
        let (left, right) = footer(e, now, &Local);
        let rating = self.shared.imdb.read(cx).data().show(id).filter(|_| right.is_none());
        let notes = e.notes.clone().map(SharedString::from);

        let focus = window.use_keyed_state(("obra", id as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
        let ring = focus.is_focused(window) && window.last_input_was_keyboard();
        let width = rems(metrics.card / metrics.rem);
        let cover = art::picture(&self.shared.art, &url, theme::tinta(color.as_deref()), width, rems(metrics.card / metrics.rem / 0.7), rems(0.875), window, cx);
        let light = theme::luz(color.as_deref());
        Some(
            div()
                .id(("obra", id as u64))
                .group("obra")
                .track_focus(&focus)
                .flex_shrink_0()
                .w(width)
                .flex()
                .flex_col()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
                .child(
                    div()
                        .relative()
                        .child(cover)
                        .when(ring, |d| d.child(div().absolute().inset(px(-4.)).border_2().border_color(p.texto).rounded(rems(1.33))))
                        .children(notes.map(|n| balloon(id, n, true, window, cx).absolute().top(rems(0.5)).right(rems(0.5)))),
                )
                .children(ratio.map(|r| progress_bar(r, light).mt(rems(0.5))))
                .child(
                    div()
                        .mt(rems(0.625))
                        .line_clamp(2)
                        .text_ellipsis()
                        .line_height(rems(1.25))
                        .font_weight(FontWeight::SEMIBOLD)
                        .group_hover("obra", |d| d.text_color(light))
                        .child(title),
                )
                .child(
                    div()
                        .mt(rems(0.25))
                        .flex()
                        .justify_between()
                        .gap_2()
                        .text_size(rems(0.875))
                        .line_height(rems(1.225))
                        .whitespace_nowrap()
                        .text_color(p.suave)
                        .child(left)
                        .children(right)
                        .children(rating.map(|r| shape::imdb(("imdb", id as u64), r, ""))),
                )
                .into_any_element(),
        )
    }
}

fn height(row: &Row, m: Metrics) -> Pixels {
    let rem = m.rem;
    px(match row {
        Row::Space => 1.75 * rem,
        Row::Title(..) => 3.95 * rem,
        Row::Head => 2.625 * rem,
        Row::Line(_) => 3.75 * rem,
        // capa, barra, título em duas linhas, pé e o vão até a próxima fileira
        Row::Cards(_) => m.card / 0.7 + 7.17 * rem,
        Row::End => 2.5 * rem,
    })
}

fn balloon(id: i64, notes: SharedString, on_cover: bool, window: &mut Window, cx: &mut App) -> gpui::Stateful<Div> {
    let p = Paleta::get(cx);
    let focus = window.use_keyed_state(("coment", id as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
    let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
    let (tip, shown) = (notes.clone(), notes);
    div()
        .id(ElementId::from(("coment", id as u64)))
        .track_focus(&focus)
        .flex_shrink_0()
        .size(rems(2.25))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(transparent_black())
        .text_color(if on_cover { p.texto } else { p.suave })
        .when(on_cover, |d| d.bg(p.escuro.opacity(0.82)))
        .hover(|d| d.bg(p.texto).text_color(p.escuro))
        .focus_visible(|d| d.border_color(p.texto))
        .tooltip(move |window, cx| {
            let text = tip.clone();
            Tooltip::element(move |_, _| div().max_w(rems(20.)).child(text.clone()))
                .bg(p.texto)
                .text_color(p.escuro)
                .rounded(rems(0.625))
                .build(window, cx)
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(icon("message-square-text").size(rems(1.0625)))
        .when(keyboard, |d| {
            // na capa abre para a esquerda, para não sair pela borda da tela
            let area = div().absolute().bottom(rems(2.5)).w(rems(20.)).flex().map(|d| if on_cover { d.right_0().justify_end() } else { d.left_0() });
            d.child(deferred(area.child(div().px(rems(0.75)).py(rems(0.5)).rounded(rems(0.625)).bg(p.texto).text_color(p.escuro).child(shown))))
        })
}

fn group(p: Paleta) -> Div {
    div().flex().flex_wrap().gap(rems(0.125)).p(rems(0.25)).rounded(rems(1.5)).bg(p.moldura).border_1().border_color(p.contorno)
}

fn bold(text: impl Into<SharedString>, p: Paleta) -> Div {
    div().font_weight(FontWeight::BOLD).text_color(p.texto).child(text.into())
}

fn chip(id: &'static str, name: &'static str, value: Option<SharedString>, cx: &App) -> Button {
    let p = Paleta::get(cx);
    let button = shape::chip(id, value.is_some(), cx).pr(rems(0.75));
    let text = match value {
        Some(value) => div().flex().gap_1().child(format!("{name}:")).child(bold(value, p).text_color(p.acento)),
        None => div().child(name),
    };
    button.child(text).child(icon("chevron-down").size(rems(1.)))
}

pub(crate) fn menu_shape(menu: PopupMenu, window: &Window) -> PopupMenu {
    let rem = window.rem_size();
    menu.check_side(Side::Right).min_w(rem * 13.).max_h((rem * 28.).min(window.viewport_size().height * 0.6)).scrollable(true)
}

pub(crate) fn menu_item(text: String, count: Option<usize>) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div()
            .flex_1()
            .min_h(rems(2.25))
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .text_size(rems(1.))
            .font_weight(FontWeight::MEDIUM)
            .child(text.clone())
            .children(count.map(|n| div().text_color(Paleta::get(cx).suave).child(n.to_string())))
    })
}

fn message_box(title: impl Into<SharedString>, text: SharedString, p: Paleta) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .px(rems(1.5))
        .py(rems(2.5))
        .max_w(rems(39.))
        .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(2.)).line_height(rems(2.3)).child(title.into()))
        .child(div().mt_2().mb(rems(1.25)).text_color(p.suave).child(text))
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Paleta::get(cx);
        let page = div().size_full().flex().flex_col();
        let session = self.shared.session.clone();
        let message = match &session.read(cx).account {
            Account::Ready(_) => None,
            Account::Loading => Some(message_box("Minha lista", "Carregando sua lista...".into(), p)),
            Account::SignedOut => Some(message_box("Minha lista", "Entre com o AniList para ver sua lista aqui.".into(), p).child(
                shape::primary("abrir-config", cx).label("Entrar com o AniList").on_click(cx.listener(|this, _, window, cx| {
                    let _ = this.root.update(cx, |root, cx| root.open_settings(window, cx));
                })),
            )),
            Account::Failed(msg) => Some(message_box("Minha lista", msg.clone(), p).child(
                shape::primary("tentar", cx).label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
            )),
        };
        if let Some(message) = message {
            return page.child(message);
        }

        let rem = f32::from(window.rem_size());
        let panel = f32::from(super::panel_width(window));
        let (per_row, card) = grid(panel - 3. * rem, 10.5 * rem, rem);
        let metrics = Metrics { columns: columns(panel / rem), card, rem };
        let toolbar = self.toolbar(panel / rem, window, cx);
        if self.groups.is_empty() {
            return page.child(toolbar).child(self.empty(cx));
        }
        self.rows = self.build_rows(per_row);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(self.rows.iter().map(|r| size(px(panel), height(r, metrics))).collect());
        let list = v_virtual_list(cx.entity(), "minha-lista", sizes, move |this, range, window, cx| {
            this.render_rows(range, metrics, window, cx)
        })
        .track_scroll(&self.scroll);
        page.child(toolbar).child(div().relative().flex_1().min_h_0().child(list).child(Scrollbar::vertical(&self.scroll)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        anilist::ListEntry,
        meta::{Airing, Anime, FuzzyDate},
    };

    fn sample(status: Status, progress: u32, score: Option<f64>, anime: Anime) -> Entry {
        Entry { anime, list: ListEntry { status, progress, score }, ..Default::default() }
    }

    #[test]
    fn colunas_pela_largura() {
        let (n, width) = grid(1000., 168., 16.);
        assert_eq!(n, 5);
        assert!((width - 187.2).abs() < 0.01);
        assert_eq!(grid(100., 168., 16.), (1, 100.));
        assert_eq!(columns(101.), Columns { genres: true, format: true, year: true });
        assert_eq!(columns(88.), Columns { genres: false, format: true, year: true });
        assert_eq!(columns(60.), Columns { genres: false, format: false, year: false });
    }

    #[test]
    fn textos_do_pe_da_capa() {
        let utc = chrono::Utc;
        let anime = |episodes| Anime { episodes, ..Default::default() };
        let pair = |a: &str, b: Option<&str>| (a.to_string(), b.map(str::to_string));
        assert_eq!(footer(&sample(Status::Completed, 12, Some(9.), anime(Some(12))), 0, &utc), pair("12 de 12", Some("Nota 9,0")));
        assert_eq!(footer(&sample(Status::Current, 9, Some(9.), anime(Some(12))), 0, &utc), pair("9 de 12", Some("3 para ver")));
        let airing = Anime { next_airing: Some(Airing { episode: 8, airing_at: 86_400 }), ..Default::default() };
        assert_eq!(footer(&sample(Status::Current, 7, None, airing.clone()), 0, &utc), pair("7 vistos", Some("Ep 8 em 02/01")));
        assert_eq!(footer(&sample(Status::Paused, 0, None, anime(Some(1))), 0, &utc), pair("1 episódio", None));
        assert_eq!(footer(&sample(Status::Planning, 0, None, anime(None)), 0, &utc), pair("Sem data", None));
        let soon = Anime { upcoming: true, start: Some(FuzzyDate { year: Some(2027), month: Some(1), day: None }), ..Default::default() };
        assert_eq!(footer(&sample(Status::Planning, 0, None, soon), 0, &utc), pair("Estreia 01/2027", None));
    }

    #[test]
    fn coluna_de_data_segue_a_ordem() {
        let mut e = sample(Status::Current, 0, None, Anime::default());
        e.updated_at = 86_400;
        e.started = Some(FuzzyDate { year: Some(2020), month: Some(2), day: Some(3) });
        assert_eq!(date_cell(&e, Order::Score, &chrono::Utc).as_deref(), Some("02/01/1970"));
        assert_eq!(date_cell(&e, Order::Started, &chrono::Utc).as_deref(), Some("03/02/2020"));
        assert_eq!(date_cell(&e, Order::Added, &chrono::Utc), None);
        assert_eq!(date_column(Order::Title), (Order::Updated, "Atualizado"));
    }
}
