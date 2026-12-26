use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AnyElement, Context, Div, Entity, FocusHandle, FontWeight, HighlightStyle, MouseButton, ObjectFit, RenderImage, ScrollHandle,
    SharedString, StyledText, Subscription, Task, WeakEntity, Window, black, div, img, prelude::*, rems, transparent_black,
};
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use image::RgbaImage;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetDC, GetDIBits, ReleaseDC, SelectObject,
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::WindowsAndMessaging::GetClientRect,
};

use super::{
    art,
    filters::{fold, format_label},
    home::HomeView,
    icon, shape,
    theme::{self, Paleta},
};
use crate::{
    anilist::Status,
    app::{Nagare, Shared},
    meta::{self, Anime},
};

const DEBOUNCE: Duration = Duration::from_millis(280);
const RECENT: &str = "buscas";

/// Foto da área cliente, em BGRA. `PrintWindow` com `PW_CLIENTONLY | PW_RENDERFULLCONTENT`.
/// Chamar na thread da interface, fora de um `update`.
pub fn window_photo(hwnd: isize) -> Option<RgbaImage> {
    let hwnd = HWND(hwnd as *mut _);
    unsafe {
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect).ok()?;
        let (w, h) = (rect.right, rect.bottom);
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        // sem saída antecipada daqui até soltar os três
        let screen = GetDC(Some(hwnd));
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let previous = SelectObject(memory, bitmap.into());
        let printed = PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(3)).as_bool();
        SelectObject(memory, previous);
        let lines = GetDIBits(memory, bitmap, 0, h as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(Some(hwnd), screen);
        if !printed || lines != h {
            return None;
        }
        for p in pixels.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        RgbaImage::from_raw(w as u32, h as u32, pixels)
    }
}

struct Known<'a> {
    anime: &'a Anime,
    status: Option<Status>,
    updated: i64,
}

type Row = (Anime, Option<Status>);

#[derive(Default)]
struct Ranked<'a> {
    mine: Vec<&'a Known<'a>>,
    others: Vec<&'a Anime>,
    similar: Vec<&'a Anime>,
}

fn word_start(text: &str, query: &str) -> bool {
    text.match_indices(query.chars().next().map_or("", |c| &query[..c.len_utf8()]))
        .any(|(i, _)| text[i..].starts_with(query) && !text[..i].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric()))
}

fn weight(a: &Anime, query: &str) -> u8 {
    let title = fold(&a.title);
    if title.starts_with(query) {
        0
    } else if word_start(&title, query) {
        1
    } else if std::iter::once(&a.romaji).chain(&a.synonyms).any(|n| word_start(&fold(n), query)) {
        2
    } else if title.contains(query) || fold(&a.romaji).contains(query) {
        3
    } else {
        9
    }
}

/// A ordem e o corte do `mostraBusca` do protótipo. `known` é tudo o que o app conhece.
fn rank<'a>(query: &str, known: &'a [Known<'a>], found: &'a [Anime], similar: &'a [Anime]) -> Ranked<'a> {
    let query = fold(query);
    let weights: HashMap<i64, u8> = known.iter().map(|k| k.anime).chain(found).map(|a| (a.id, weight(a, &query))).collect();
    // meio de palavra só aparece se não houver nada melhor
    let cut = if known.iter().any(|k| weights[&k.anime.id] < 3) { 3 } else { 9 };
    let mut local: Vec<&Known> = known.iter().filter(|k| weights[&k.anime.id] < cut).collect();
    local.sort_by_key(|k| (weights[&k.anime.id], std::cmp::Reverse(k.updated)));
    let listed = |id: i64| known.iter().any(|k| k.anime.id == id && k.status.is_some());
    let mine: Vec<&Known> = local.iter().copied().filter(|k| k.status.is_some()).take(5).collect();
    let mut others: Vec<&Anime> = Vec::new();
    for a in found.iter().chain(local.iter().map(|k| k.anime)) {
        if !listed(a.id) && others.iter().all(|o| o.id != a.id) {
            others.push(a);
        }
    }
    others.sort_by_key(|a| weights[&a.id]);
    others.truncate(8);
    let similar = similar
        .iter()
        .filter(|a| mine.iter().all(|k| k.anime.id != a.id) && others.iter().all(|o| o.id != a.id))
        .take(9)
        .collect();
    Ranked { mine, others, similar }
}

fn highlight(text: &str, query: &str) -> Option<std::ops::Range<usize>> {
    let (folded, query) = (fold(text), fold(query));
    if query.is_empty() || folded.chars().count() != text.chars().count() {
        return None;
    }
    let start = folded[..folded.find(&query)?].chars().count();
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    Some(at(start)..at(start + query.chars().count()))
}

fn marked(text: &str, query: &str, color: gpui::Hsla) -> StyledText {
    let style = HighlightStyle { color: Some(color), ..Default::default() };
    StyledText::new(text.to_string()).with_highlights(highlight(text, query).map(|range| (range, style)))
}

fn other_name<'a>(a: &'a Anime, query: &str) -> Option<&'a String> {
    let query = fold(query);
    if query.is_empty() || fold(&a.title).contains(&query) {
        return None;
    }
    std::iter::once(&a.romaji).chain(&a.synonyms).find(|n| fold(n).contains(&query))
}

fn remember(mut recent: Vec<String>, query: &str) -> Vec<String> {
    recent.retain(|r| fold(r) != fold(query));
    recent.insert(0, query.to_string());
    recent.truncate(4);
    recent
}

#[derive(Clone)]
enum Choice {
    Recent(String),
    Anime(i64),
}

pub struct SearchView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    home: Entity<HomeView>,
    input: Entity<InputState>,
    pub open: bool,
    photo: Option<Arc<RenderImage>>,
    previous_focus: Option<FocusHandle>,
    query: String,
    /// Muda a cada abertura: a foto de uma abertura velha não vale.
    opened: u64,
    selected: usize,
    choices: Vec<Choice>,
    answers: HashMap<String, Rc<meta::Search>>,
    failed: Option<String>,
    due: bool,
    busy: bool,
    timer: Option<Task<()>>,
    recent: Vec<String>,
    scroll: ScrollHandle,
    _subs: [Subscription; 2],
}

impl SearchView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, home: Entity<HomeView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar anime"));
        let _subs = [
            cx.subscribe(&input, |this, input, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    let q = input.read(cx).value().trim().to_string();
                    this.typed(q, cx);
                }
            }),
            cx.observe(&home, |_, _, cx| cx.notify()),
        ];
        let recent = shared.db.setting(RECENT).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        SearchView {
            shared,
            root,
            home,
            input,
            open: false,
            photo: None,
            previous_focus: None,
            query: String::new(),
            opened: 0,
            selected: 0,
            choices: Vec::new(),
            answers: HashMap::new(),
            failed: None,
            due: false,
            busy: false,
            timer: None,
            recent,
            scroll: ScrollHandle::new(),
            _subs,
        }
    }

    pub fn show(&mut self, shot: Option<RgbaImage>, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.opened += 1;
        self.previous_focus = window.focused(cx);
        if let Some(shot) = shot {
            let (opened, rem) = (self.opened, f32::from(window.rem_size()) * window.scale_factor());
            let blurred = cx.background_executor().spawn(async move { art::frosted(&shot, rem) });
            cx.spawn(async move |this, cx| {
                let photo = blurred.await;
                let _ = this.update(cx, |this, cx| {
                    if this.open && this.opened == opened {
                        this.photo = Some(photo);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.set_query(query, window, cx);
    }

    pub fn set_query(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            i.set_value(q.clone(), window, cx);
            i.focus(window, cx);
        });
        self.typed(q.trim().to_string(), cx);
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
        window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
    }

    /// Fecha sem mexer no foco: a tela por baixo mudou.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.timer = None;
        self.previous_focus = None;
        if let Some(photo) = self.photo.take() {
            cx.drop_image(photo, None);
        }
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.previous_focus.take() {
            Some(focus) => focus.focus(window, cx),
            None => window.blur(cx),
        }
        self.dismiss(cx);
    }

    fn typed(&mut self, q: String, cx: &mut Context<Self>) {
        if q == self.query && self.timer.is_some() {
            return;
        }
        self.query = q;
        self.selected = 0;
        self.failed = None;
        self.due = false;
        self.scroll.set_offset(Default::default());
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.due = true;
                this.fetch(cx);
            });
        }));
        cx.notify();
    }

    /// Um pedido ao AniList por vez: o termo novo espera o anterior voltar.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let q = self.query.clone();
        if !self.open || !self.due || self.busy || q.chars().count() < 2 || self.answers.contains_key(&q) {
            return;
        }
        self.busy = true;
        let (http, term) = (self.shared.http.clone(), q.clone());
        let found = self.shared.paced(async move { meta::search_anime(&http, &term).await });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match found {
                    Ok(found) => drop(this.answers.insert(q.clone(), Rc::new(found))),
                    Err(_) => this.failed = Some(q.clone()),
                }
                // resposta de um termo antigo fica guardada, mas não aparece: busca o de agora
                if this.query != q {
                    this.fetch(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn known<'a>(&'a self, cx: &'a gpui::App) -> Vec<Known<'a>> {
        let mut seen = std::collections::HashSet::new();
        let entries = self.shared.session.read(cx).data().map_or(&[][..], |d| &d.entries);
        let listed = entries.iter().map(|e| Known { anime: &e.anime, status: Some(e.list.status), updated: e.updated_at });
        let answers = self.answers.values().flat_map(|r| r.found.iter().chain(&r.similar));
        let unlisted = self.home.read(cx).trending.iter().chain(answers).map(|anime| Known { anime, status: None, updated: 0 });
        listed.chain(unlisted).filter(|k| seen.insert(k.anime.id)).collect()
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Recent(q) => self.set_query(q, window, cx),
            Choice::Anime(id) => {
                let Some(anime) = self.known(cx).iter().find(|k| k.anime.id == id).map(|k| k.anime.clone()) else { return };
                if !self.query.is_empty() {
                    self.recent = remember(std::mem::take(&mut self.recent), &self.query);
                    let (db, saved) = (self.shared.db.clone(), serde_json::json!(self.recent).to_string());
                    // shortcut: falha ao gravar só perde as buscas recentes
                    cx.background_executor().spawn(async move { drop(db.set_setting(RECENT, &saved)) }).detach();
                }
                self.close(window, cx);
                // adiado: a navegação fecha a busca, que ainda está sendo atualizada aqui
                let root = self.root.clone();
                window.defer(cx, move |window, cx| drop(root.update(cx, |root, cx| root.open_episodes(anime, window, cx))));
            }
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.choices.len();
        if n > 0 {
            self.selected = (self.selected + if forward { 1 } else { n - 1 }) % n;
            // o filho de cada escolha na lista rolável é calculado no desenho
            cx.notify();
        }
    }

    fn option(&self, index: usize, choice: Choice, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = Paleta::get(cx);
        div()
            .id(("achado", index))
            .cursor_pointer()
            .rounded(rems(1.14))
            .when(index == self.selected, |d| d.bg(p.alto))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != index {
                    this.selected = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.choose(choice.clone(), window, cx)))
    }

    fn row(&self, index: usize, a: &Anime, status: Option<Status>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paleta::get(cx);
        let color = theme::tinta(a.color.as_deref());
        let cover = art::picture(&self.shared.art, &a.cover_medium, color, rems(2.75), rems(3.93), rems(0.375), window, cx);
        let mut facts: Vec<String> = Vec::new();
        facts.extend(a.format.as_deref().map(|f| format_label(f).to_string()));
        facts.extend(a.start.and_then(|d| d.year).map(|y| y.to_string()));
        facts.extend(a.episodes.map(|n| format!("{n} {}", if n > 1 { "episódios" } else { "episódio" })));
        let facts = facts.join(", ");
        let (small, range) = match other_name(a, &self.query) {
            Some(name) => (if facts.is_empty() { name.clone() } else { format!("{name}, {facts}") }, highlight(name, &self.query)),
            None => (facts, None),
        };
        let style = HighlightStyle { color: Some(p.acento), ..Default::default() };
        // fora da lista, a nota só aparece na página do anime
        let rating = status.and_then(|_| self.shared.imdb.read(cx).data().show(a.id));
        self.option(index, Choice::Anime(a.id), cx)
            .flex()
            .items_center()
            .gap(rems(0.875))
            .p(rems(0.375))
            .pr(rems(0.875))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(marked(&a.title, &self.query, p.acento)))
                    .child(
                        div()
                            .mt(rems(0.125))
                            .truncate()
                            .text_size(rems(0.875))
                            .text_color(p.suave)
                            .child(StyledText::new(small).with_highlights(range.map(|r| (r, style)))),
                    ),
            )
            .children(status.map(|s| shape::badge(s.label(), false, cx).flex_shrink_0()))
            .children(rating.map(|r| shape::imdb(("imdb", a.id as u64), r, "")))
            .into_any_element()
    }
}

fn group_title(text: String, cx: &gpui::App) -> AnyElement {
    let p = Paleta::get(cx);
    div()
        .flex_shrink_0()
        .px(rems(0.625))
        .pt(rems(1.))
        .pb(rems(0.375))
        .text_size(rems(0.875))
        .text_color(p.suave)
        .font_weight(FontWeight::MEDIUM)
        .child(text)
        .into_any_element()
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Paleta::get(cx);
        let query = self.query.clone();
        let answer = self.answers.get(&query).cloned();

        // os dados saem das entidades antes de desenhar: as linhas precisam do `cx` livre
        let mut sections: Vec<(String, Vec<Row>)> = Vec::new();
        let mut similar: (String, Vec<Anime>) = Default::default();
        let mut recent = Vec::new();
        if query.is_empty() {
            recent = self.recent.clone();
            let trending = self.home.read(cx).trending.iter().filter(|a| a.episodes.is_some_and(|n| n < 60));
            let session = self.shared.session.read(cx);
            let hot = trending.take(6).map(|a| (a.clone(), session.entry(a.id).map(|e| e.status))).collect();
            sections.push(("Em alta agora".into(), hot));
        } else {
            let known = self.known(cx);
            let empty = meta::Search::default();
            let found = answer.as_deref().unwrap_or(&empty);
            let ranked = rank(&query, &known, &found.found, &found.similar);
            let mine: Vec<_> = ranked.mine.iter().map(|k| (k.anime.clone(), k.status)).collect();
            let others = ranked.others.iter().map(|&a| (a.clone(), None)).collect();
            let title = if mine.is_empty() { "Animes" } else { "Outros animes" };
            sections.push(("Na sua lista".into(), mine));
            sections.push((title.into(), others));
            let top = found.similar_to.and_then(|id| known.iter().find(|k| k.anime.id == id));
            similar = (
                format!("Quem viu {} também gostou", top.map_or("", |k| &k.anime.title)),
                ranked.similar.into_iter().cloned().collect(),
            );
        }
        let count: usize = sections.iter().map(|s| s.1.len()).sum();
        let total = recent.len() + count + similar.1.len();
        self.selected = self.selected.min(total.saturating_sub(1));

        let mut choices = Vec::new();
        let mut children: Vec<AnyElement> = Vec::new();
        let mut selected_child = 0;
        if !recent.is_empty() {
            children.push(group_title("Buscas recentes".into(), cx));
            for term in recent {
                let index = choices.len();
                if index == self.selected {
                    selected_child = children.len();
                }
                choices.push(Choice::Recent(term.clone()));
                children.push(
                    self.option(index, Choice::Recent(term.clone()), cx)
                        .flex_shrink_0()
                        .h(rems(2.5))
                        .flex()
                        .items_center()
                        .gap(rems(0.875))
                        .px(rems(0.375))
                        .child(div().w(rems(2.75)).flex().justify_center().child(icon("clock").size(rems(1.125)).text_color(p.suave)))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(term))
                        .into_any_element(),
                );
            }
        }
        for (title, list) in sections {
            if list.is_empty() {
                continue;
            }
            children.push(group_title(title, cx));
            for (anime, status) in list {
                let index = choices.len();
                if index == self.selected {
                    selected_child = children.len();
                }
                choices.push(Choice::Anime(anime.id));
                children.push(self.row(index, &anime, status, window, cx));
            }
        }
        if !similar.1.is_empty() {
            children.push(group_title(similar.0, cx));
            let mut tiles = Vec::new();
            for anime in similar.1 {
                let index = choices.len();
                if index == self.selected {
                    selected_child = children.len();
                }
                choices.push(Choice::Anime(anime.id));
                let color = theme::tinta(anime.color.as_deref());
                let cover = art::picture(&self.shared.art, &anime.cover, color, rems(6.5), rems(9.29), rems(0.875), window, cx);
                tiles.push(
                    self.option(index, Choice::Anime(anime.id), cx)
                        .flex_shrink_0()
                        .w(rems(6.75))
                        .p(rems(0.125))
                        .child(cover)
                        .child(
                            div()
                                .mt(rems(0.375))
                                .line_clamp(2)
                                .text_ellipsis()
                                .text_size(rems(0.875))
                                .line_height(rems(1.1))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(anime.title),
                        ),
                );
            }
            children.push(
                div()
                    .id("parecidos")
                    .flex_shrink_0()
                    .flex()
                    .gap(rems(0.75))
                    .px(rems(0.625))
                    .pb(rems(0.75))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .children(tiles)
                    .into_any_element(),
            );
        }
        self.choices = choices;
        if window.last_input_was_keyboard() {
            // no primeiro, o título do grupo aparece junto
            self.scroll.scroll_to_item(if self.selected == 0 { 0 } else { selected_child });
        }

        let state: Option<SharedString> = if query.is_empty() {
            None
        } else if query.chars().count() < 2 {
            (count == 0).then(|| "Digite mais uma letra.".into())
        } else if answer.is_some() {
            (count == 0).then(|| format!("Nada encontrado para “{query}”. Tente o nome em japonês (romaji) ou só uma parte do título.").into())
        } else if self.failed.as_ref() == Some(&query) {
            Some("O AniList não respondeu. Mostrando só o que está no seu PC.".into())
        } else {
            Some("Procurando no AniList".into())
        };

        let viewport = window.viewport_size();
        let rem = window.rem_size();
        let field = div()
            .flex_shrink_0()
            .h(rems(3.))
            .flex()
            .items_center()
            .gap(rems(0.75))
            .px(rems(0.875))
            .child(icon("search").size(rems(1.25)).text_color(p.suave))
            .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).text_size(rems(1.125)).px_0()))
            .child(div().text_size(rems(0.8125)).text_color(p.suave).child("Esc"));
        let dialog = div()
            .id("busca")
            .occlude()
            .mt(rems(0.5))
            .w((rem * 46.).min(viewport.width - rem * 2.))
            .max_h(viewport.height - rem * 5.)
            .flex()
            .flex_col()
            .p(rems(0.5))
            .rounded(rems(1.6))
            .bg(p.cartao)
            .border_1()
            .border_color(p.linha)
            .shadow_2xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(
                div()
                    .id("achados")
                    .flex_shrink(1.)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .mt(rems(0.25))
                    .border_t_1()
                    .border_color(p.linha)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(children),
            )
            .children(state.map(|s| div().flex_shrink_0().p(rems(0.625)).text_size(rems(0.875)).text_color(p.suave).child(s)));
        div()
            .id("fundo-busca")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .bg(p.moldura)
            .text_color(p.texto)
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                this.step(false, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.step(true, cx);
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                if let Some(choice) = this.choices.get(this.selected).cloned() {
                    this.choose(choice, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx)))
            .children(self.photo.clone().map(|photo| img(photo).absolute().inset_0().size_full().object_fit(ObjectFit::Fill)))
            .child(div().absolute().inset_0().bg(if self.photo.is_some() { black().opacity(0.3) } else { transparent_black() }))
            .child(dialog.relative())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anime(id: i64, title: &str, romaji: &str, synonyms: &[&str]) -> Anime {
        Anime { id, title: title.into(), romaji: romaji.into(), synonyms: synonyms.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn known<'a>(list: &'a [Anime], listed: &[(i64, i64)]) -> Vec<Known<'a>> {
        list.iter()
            .map(|anime| {
                let mine = listed.iter().find(|l| l.0 == anime.id);
                Known { anime, status: mine.map(|_| Status::Completed), updated: mine.map_or(0, |l| l.1) }
            })
            .collect()
    }

    fn ids(list: &[&Anime]) -> Vec<i64> {
        list.iter().map(|a| a.id).collect()
    }

    #[test]
    fn ordem_com_oshi() {
        let all = [
            anime(1, "Otaku Vampire's Love Bite", "Oshi ni Amagami", &[]),
            anime(2, "[Oshi no Ko] Final Season", "", &[]),
            anime(3, "OSHI NO KO", "", &[]),
            anime(4, "Koshi no Kanbai", "", &[]),
            anime(5, "OSHI NO KO Season 2", "", &[]),
            anime(6, "Sem relação", "", &[]),
        ];
        let known = known(&all, &[(3, 10), (6, 20)]);
        let r = rank("oshi", &known, &[], &[]);
        assert_eq!(r.mine.iter().map(|k| k.anime.id).collect::<Vec<_>>(), [3]);
        assert_eq!(ids(&r.others), [5, 2, 1]);
    }

    #[test]
    fn meio_de_palavra_so_sem_coisa_melhor() {
        let all = [anime(1, "Koshi no Kanbai", "", &[]), anime(2, "Nada", "", &[])];
        assert_eq!(ids(&rank("oshi", &known(&all, &[]), &[], &[]).others), [1]);
        // o que o AniList achou por outro motivo aparece por último, e o que está na lista não repete
        let found = [anime(3, "Outro", "", &[]), anime(4, "Oshi!", "", &[]), anime(5, "Meu", "", &[])];
        let listed = [anime(5, "Meu", "", &[])];
        let k = known(&listed, &[(5, 1)]);
        let similar = [anime(4, "Oshi!", "", &[]), anime(8, "Parecido", "", &[]), anime(5, "Meu", "", &[])];
        let r = rank("oshi", &k, &found, &similar);
        assert_eq!((ids(&r.others), ids(&r.similar)), (vec![4, 3], vec![8, 5]));
    }

    #[test]
    fn mais_recente_primeiro_e_no_maximo_cinco_na_lista() {
        let all: Vec<Anime> = (1..=7).map(|i| anime(i, "Ação", "", &[])).collect();
        let listed: Vec<(i64, i64)> = (1..=7).map(|i| (i, i)).collect();
        let r = known(&all, &listed);
        assert_eq!(rank("acao", &r, &[], &[]).mine.iter().map(|k| k.anime.id).collect::<Vec<_>>(), [7, 6, 5, 4, 3]);
    }

    #[test]
    fn destaque_outro_nome_e_recentes() {
        assert_eq!(highlight("Ação Oshi", "acao"), Some(0.."Ação".len()));
        assert_eq!(highlight("Ação Oshi", "OSHI"), Some("Ação ".len().."Ação Oshi".len()));
        assert_eq!((highlight("abc", ""), highlight("abc", "z")), (None, None));
        let a = anime(1, "Love Bite", "Oshi ni Amagami", &[]);
        assert_eq!(other_name(&a, "oshi").map(String::as_str), Some("Oshi ni Amagami"));
        assert_eq!(other_name(&a, "love"), None);
        let recent = ["b", "a", "c", "d"].map(String::from).to_vec();
        assert_eq!(remember(recent.clone(), "A"), ["A", "b", "c", "d"]);
        assert_eq!(remember(recent, "novo"), ["novo", "b", "a", "c"]);
    }
}
