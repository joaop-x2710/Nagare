use std::{collections::HashMap, ops::Range, sync::Arc};

use chrono::{Datelike as _, Local};
use gpui::{
    AnyElement, App, Context, ObjectFit, RenderImage, SharedString, Subscription, Task, UniformListScrollHandle,
    WeakEntity, Window, div, img, prelude::*, px, rgba, uniform_list,
};
use gpui_component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    tab::TabBar,
};

use crate::{
    anilist::{self, AnimeStats, AuthError, Entry, ListEntry, Status, Viewer},
    app::{Nagare, Shared},
    date,
    ui::{self, account},
};

struct Data {
    viewer: Viewer,
    entries: Vec<Entry>,
}

enum State {
    Loading,
    SignedOut,
    Failed(SharedString),
    Ready(Data),
}

pub struct LibraryView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    state: State,
    tab: usize,
    /// Índices em `entries` da aba aberta.
    rows: Vec<usize>,
    scroll: UniformListScrollHandle,
    /// Capas já pedidas nesta aba; `None` enquanto não chega ou se falhou.
    covers: HashMap<String, Option<Arc<RenderImage>>>,
    /// Muda a cada limpeza: capa pedida antes dela não é guardada.
    generation: u32,
    avatar_url: Option<String>,
    avatar: Option<Arc<RenderImage>>,
    loading: bool,
    pending: Option<Task<()>>,
    _release: Subscription,
}

impl LibraryView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _release = cx.on_release_in(window, |this, window, cx| {
            this.drop_covers(window, cx);
            if let Some(avatar) = this.avatar.take() {
                cx.drop_image(avatar, Some(window));
            }
        });
        let mut view = LibraryView {
            shared,
            root,
            state: State::Loading,
            tab: 0,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            covers: HashMap::new(),
            generation: 0,
            avatar_url: None,
            avatar: None,
            loading: false,
            pending: None,
            _release,
        };
        view.load(window, cx);
        view
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        if !matches!(self.state, State::Ready(_)) {
            self.state = State::Loading;
        }
        let shared = self.shared.clone();
        let read = account::read_token(cx);
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let fetched = match read.await {
                Ok(token) => {
                    let http = shared.http.clone();
                    shared
                        .net(async move {
                            let viewer = anilist::viewer(&http, &token).await?;
                            let entries = anilist::list(&http, &token, viewer.id).await?;
                            Ok(Data { viewer, entries })
                        })
                        .await
                }
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match fetched {
                    Ok(data) => this.show(data, window, cx),
                    Err(AuthError::Invalid) => {
                        this.drop_covers(window, cx);
                        this.state = State::SignedOut;
                    }
                    Err(AuthError::Other(msg)) => {
                        if matches!(this.state, State::Ready(_)) {
                            ui::toast(msg, window, cx);
                        } else {
                            this.state = State::Failed(msg.into());
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show(&mut self, data: Data, window: &mut Window, cx: &mut Context<Self>) {
        let url = data.viewer.avatar.as_ref().and_then(|a| a.medium.clone());
        if url != self.avatar_url || self.avatar.is_none() {
            if let Some(old) = self.avatar.take() {
                cx.drop_image(old, Some(window));
            }
            self.avatar_url = url.clone();
            if let Some(url) = url {
                let avatar = ui::fetch_cover(&self.shared, url.clone(), cx);
                cx.spawn(async move |this, cx| {
                    let Some(image) = avatar.await else { return };
                    let _ = this.update(cx, |this, cx| {
                        if this.avatar_url.as_ref() == Some(&url) {
                            this.avatar = Some(image);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        self.state = State::Ready(data);
        self.filter();
    }

    fn filter(&mut self) {
        let State::Ready(data) = &self.state else { return };
        self.rows = tab_rows(&data.entries, Status::ALL[self.tab]);
    }

    /// Aplica a resposta de uma escrita, sem pedido novo.
    pub fn update_entry(&mut self, media_id: i64, list: ListEntry, cx: &mut Context<Self>) {
        let State::Ready(data) = &mut self.state else { return };
        set_entry(&mut data.entries, media_id, list);
        self.filter();
        cx.notify();
    }

    fn select_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        self.drop_covers(window, cx);
        self.scroll = UniformListScrollHandle::new();
        self.filter();
        cx.notify();
    }

    fn drop_covers(&mut self, window: &mut Window, cx: &mut App) {
        self.generation += 1;
        for (_, cover) in self.covers.drain() {
            if let Some(cover) = cover {
                cx.drop_image(cover, Some(window));
            }
        }
    }

    fn request_cover(&mut self, url: String, cx: &mut Context<Self>) {
        if url.is_empty() || self.covers.contains_key(&url) {
            return;
        }
        self.covers.insert(url.clone(), None);
        let cover = ui::fetch_cover(&self.shared, url.clone(), cx);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let Some(image) = cover.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.covers.insert(url, Some(image));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready(data) = &self.state else { return };
        let Some(entry) = data.entries.get(index) else { return };
        let anime = entry.anime.clone();
        let _ = self.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let visible: Vec<usize> = self.rows.get(range).unwrap_or_default().to_vec();
        if let State::Ready(data) = &self.state {
            let urls: Vec<String> = visible.iter().map(|&i| data.entries[i].anime.cover.clone()).collect();
            for url in urls {
                self.request_cover(url, cx);
            }
        }
        let State::Ready(data) = &self.state else { return Vec::new() };
        let t = cx.theme();
        let (muted, muted_fg, border) = (t.muted, t.muted_foreground, t.border);
        let year = Local::now().year();
        visible
            .into_iter()
            .map(|i| {
                let e = &data.entries[i];
                let cover = self.covers.get(&e.anime.cover).cloned().flatten();
                div()
                    .id(("entrada", i))
                    .w_full()
                    .h(px(72.))
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .border_b_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|d| d.bg(rgba(0xffffff0d)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(i, window, cx)))
                    .child(
                        div()
                            .w(px(40.))
                            .h(px(56.))
                            .flex_shrink_0()
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(muted)
                            .children(cover.map(|c| img(c).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(e.anime.title.clone()))
                            .child(div().text_sm().text_color(muted_fg).child(progress_text(e))),
                    )
                    .children(date_text(e, year, &Local).map(|d| div().flex_shrink_0().text_sm().text_color(muted_fg).child(d)))
                    .into_any_element()
            })
            .collect()
    }

    fn render_ready(&self, data: &Data, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (muted, muted_fg) = (t.muted, t.muted_foreground);
        let labels = Status::ALL.map(|s| format!("{} ({})", s.label(), tab_rows(&data.entries, s).len()));
        let list = if self.rows.is_empty() {
            div().text_color(muted_fg).child("Nada aqui.").into_any_element()
        } else {
            uniform_list("minha-lista", self.rows.len(), cx.processor(|this, range, _, cx| this.render_rows(range, cx)))
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(48.))
                            .flex_shrink_0()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(muted)
                            .children(self.avatar.clone().map(|a| img(a).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(data.viewer.name.clone())
                            .child(div().text_sm().text_color(muted_fg).child(stats_text(&data.viewer.statistics.anime))),
                    ),
            )
            .child(
                TabBar::new("abas")
                    .children(labels)
                    .selected_index(self.tab)
                    .on_click(cx.listener(|this, tab: &usize, window, cx| this.select_tab(*tab, window, cx))),
            )
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

fn tab_rows(entries: &[Entry], status: Status) -> Vec<usize> {
    (0..entries.len()).filter(|&i| entries[i].list.status == status).collect()
}

fn set_entry(entries: &mut [Entry], media_id: i64, list: ListEntry) {
    if let Some(e) = entries.iter_mut().find(|e| e.anime.id == media_id) {
        e.list = list;
    }
}

/// Uma casa decimal, com vírgula.
pub(crate) fn decimal(n: f64) -> String {
    format!("{n:.1}").replace('.', ",")
}

fn stats_text(s: &AnimeStats) -> String {
    let mut text = format!("{} animes · {} episódios · {} dias", s.count, s.episodes_watched, s.minutes_watched / (60 * 24));
    if s.mean_score > 0.0 {
        text += &format!(" · nota média {}", decimal(s.mean_score / 10.0));
    }
    text
}

fn progress_text(e: &Entry) -> String {
    let mut text = progress_label(e.list.progress, e.anime.episodes);
    if let Some(score) = e.list.score {
        text += &format!(" · nota {}", decimal(score));
    }
    text
}

pub(crate) fn progress_label(progress: u32, total: Option<u32>) -> String {
    match total {
        Some(total) => format!("{progress} de {total}"),
        None if progress == 0 => "Não começou".to_string(),
        None => format!("Episódio {progress}"),
    }
}

fn date_text<Tz: chrono::TimeZone>(e: &Entry, year: i32, tz: &Tz) -> Option<String> {
    if let Some(a) = e.anime.next_airing {
        return Some(format!("Ep {} {}", a.episode, date::date_time(a.airing_at, year, tz)?));
    }
    let p = e.premiere?;
    Some(format!("Estreia {}", date::premiere(p.year, p.month, p.day)?))
}

impl Render for LibraryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_fg = cx.theme().muted_foreground;
        let message = |text: SharedString| div().text_color(muted_fg).child(text);
        let body = match &self.state {
            State::Loading => message("Carregando sua lista...".into()).into_any_element(),
            State::SignedOut => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(message("Entre com o AniList em Configurações para ver sua lista.".into()))
                .child(Button::new("abrir-config").label("Abrir Configurações").on_click(cx.listener(|this, _, window, cx| {
                    let _ = this.root.update(cx, |root, cx| root.open_settings(window, cx));
                })))
                .into_any_element(),
            State::Failed(msg) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(message(msg.clone()))
                .child(Button::new("tentar").label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))))
                .into_any_element(),
            State::Ready(data) => self.render_ready(data, cx),
        };
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .child(Button::new("voltar").ghost().label("Voltar").on_click(cx.listener(|this, _, _, cx| {
                let _ = this.root.update(cx, |root, cx| root.show_search(cx));
            })))
            .child(div().flex_1().text_xl().child("Minha lista"))
            .child(Button::new("atualizar").ghost().label("Atualizar").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))));
        div().size_full().flex().flex_col().gap_4().p_6().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{anilist::StartDate, meta::{Airing, Anime}};

    #[test]
    fn atualizar_entrada_troca_de_aba() {
        let entry = |id, status| Entry {
            anime: Anime { id, title: "x".into(), romaji: "x".into(), english: None, cover: String::new(), episodes: None, next_airing: None, upcoming: false },
            list: ListEntry { status, progress: 1, score: None },
            premiere: None,
        };
        let mut entries = [entry(1, Status::Current), entry(2, Status::Current), entry(3, Status::Paused)];
        let new = ListEntry { status: Status::Completed, progress: 12, score: Some(9.0) };
        let others = [entries[1].list, entries[2].list];
        set_entry(&mut entries, 1, new);
        set_entry(&mut entries, 99, new);
        assert_eq!(tab_rows(&entries, Status::Current), [1]);
        assert_eq!(tab_rows(&entries, Status::Completed), [0]);
        assert_eq!(tab_rows(&entries, Status::Paused), [2]);
        assert_eq!((entries[0].list, [entries[1].list, entries[2].list]), (new, others));
    }

    #[test]
    fn textos_da_lista() {
        let mut e = Entry {
            anime: Anime {
                id: 1,
                title: "x".into(),
                romaji: "x".into(),
                english: None,
                cover: String::new(),
                episodes: Some(12),
                next_airing: None,
                upcoming: false,
            },
            list: ListEntry { status: Status::Current, progress: 5, score: Some(8.5) },
            premiere: None,
        };
        let utc = chrono::Utc;
        assert_eq!(progress_text(&e), "5 de 12 · nota 8,5");
        assert_eq!(date_text(&e, 2026, &utc), None);
        e.anime.episodes = None;
        e.list.score = None;
        assert_eq!(progress_text(&e), "Episódio 5");
        e.list.progress = 0;
        assert_eq!(progress_text(&e), "Não começou");
        e.premiere = Some(StartDate { year: Some(2027), month: Some(1), day: Some(12) });
        assert_eq!(date_text(&e, 2026, &utc).as_deref(), Some("Estreia 12/01/2027"));
        e.anime.next_airing = Some(Airing { episode: 8, airing_at: 0 });
        assert_eq!(date_text(&e, 1970, &utc).as_deref(), Some("Ep 8 qui, 01/01 às 00:00"));

        let mut s = AnimeStats { count: 312, episodes_watched: 4210, minutes_watched: 68 * 1440 + 5, mean_score: 73.6 };
        assert_eq!(stats_text(&s), "312 animes · 4210 episódios · 68 dias · nota média 7,4");
        s.mean_score = 0.0;
        assert_eq!(stats_text(&s), "312 animes · 4210 episódios · 68 dias");
    }
}
