use std::ops::Range;

use chrono::{Datelike as _, Local};
use gpui::{
    AnyElement, Context, SharedString, Subscription, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px,
    rems, rgba, uniform_list,
};
use gpui_component::{
    ActiveTheme as _,
    button::Button,
    tab::TabBar,
};

use crate::{
    anilist::{AnimeStats, Entry, Status},
    app::{Nagare, Shared},
    date,
    session::{Account, Data},
    ui::{self, art, theme},
};

pub struct LibraryView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    tab: usize,
    /// Índices em `entries` da aba aberta.
    rows: Vec<usize>,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

fn status_of(tab: usize) -> Option<Status> {
    tab.checked_sub(1).map(|i| Status::ALL[i])
}

impl LibraryView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, status: Option<Status>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(&shared.session, |this, _, cx| {
            this.filter(cx);
            cx.notify();
        });
        let tab = status.and_then(|s| Status::ALL.iter().position(|x| *x == s)).map_or(0, |i| i + 1);
        let mut view = LibraryView { shared, root, tab, rows: Vec::new(), scroll: UniformListScrollHandle::new(), _sub };
        view.filter(cx);
        view
    }

    pub fn status(&self) -> Option<Status> {
        status_of(self.tab)
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        self.shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
    }

    fn filter(&mut self, cx: &Context<Self>) {
        let status = self.status();
        self.rows = self.shared.session.read(cx).data().map_or_else(Vec::new, |d| tab_rows(&d.entries, status));
    }

    fn select_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        self.scroll = UniformListScrollHandle::new();
        self.filter(cx);
        cx.notify();
    }

    fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.shared.session.read(cx).data().and_then(|d| d.entries.get(index)) else { return };
        let anime = entry.anime.clone();
        let _ = self.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let visible: Vec<usize> = self.rows.get(range).unwrap_or_default().to_vec();
        let session = self.shared.session.clone();
        let art = self.shared.art.clone();
        let year = Local::now().year();
        visible
            .into_iter()
            .filter_map(|i| {
                let e = session.read(cx).data()?.entries.get(i)?;
                let (url, color) = (e.anime.cover_medium.clone(), theme::tinta(e.anime.color.as_deref()));
                let (title, progress, date) = (e.anime.title.clone(), progress_text(e), date_text(e, year, &Local));
                let (muted_fg, border) = (cx.theme().muted_foreground, cx.theme().border);
                let cover = art::picture(&art, &url, color, rems(2.5), rems(3.5), rems(0.3125), window, cx);
                Some(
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
                        .child(cover)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                                .child(div().text_sm().text_color(muted_fg).child(progress)),
                        )
                        .children(date.map(|d| div().flex_shrink_0().text_sm().text_color(muted_fg).child(d)))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_ready(&self, data: &Data, avatar: AnyElement, cx: &Context<Self>) -> AnyElement {
        let muted_fg = cx.theme().muted_foreground;
        let labels = (0..=Status::ALL.len()).map(|tab| {
            let status = status_of(tab);
            format!("{} ({})", status.map_or("Todos", Status::label), tab_rows(&data.entries, status).len())
        });
        let list = if self.rows.is_empty() {
            div().text_color(muted_fg).child("Nada aqui.").into_any_element()
        } else {
            uniform_list("minha-lista", self.rows.len(), cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)))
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
                div().flex().items_center().gap_3().child(avatar).child(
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
                    .on_click(cx.listener(|this, tab: &usize, _, cx| this.select_tab(*tab, cx))),
            )
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

fn tab_rows(entries: &[Entry], status: Option<Status>) -> Vec<usize> {
    (0..entries.len()).filter(|&i| status.is_none_or(|s| entries[i].list.status == s)).collect()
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
    let p = e.anime.start.filter(|_| e.anime.upcoming)?;
    Some(format!("Estreia {}", date::premiere(p.year, p.month, p.day)?))
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_fg = cx.theme().muted_foreground;
        let message = |text: SharedString| div().text_color(muted_fg).child(text);
        let session = self.shared.session.clone();
        let viewer = session.read(cx).data().map(|d| (d.viewer.name.clone(), d.viewer.avatar.as_ref().and_then(|a| a.medium.clone())));
        let (name, url) = viewer.map_or((None, None), |(n, u)| (Some(n), u));
        let face = ui::shell::avatar(&self.shared, name.as_deref(), url.as_deref(), rems(3.), window, cx).into_any_element();
        let body = match &session.read(cx).account {
            Account::Loading => message("Carregando sua lista...".into()).into_any_element(),
            Account::SignedOut => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(message("Entre com o AniList em Configurações para ver sua lista.".into()))
                .child(Button::new("abrir-config").label("Abrir Configurações").on_click(cx.listener(|this, _, window, cx| {
                    let _ = this.root.update(cx, |root, cx| root.open_settings(window, cx));
                })))
                .into_any_element(),
            Account::Failed(msg) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(message(msg.clone()))
                .child(Button::new("tentar").label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))))
                .into_any_element(),
            Account::Ready(data) => self.render_ready(data, face, cx),
        };
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .child(div().flex_1().text_xl().child("Minha lista"))
            .child(ui::shape::ghost("atualizar", cx).label("Atualizar").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))));
        div().size_full().flex().flex_col().gap_4().p_6().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        anilist::ListEntry,
        meta::{Airing, Anime, FuzzyDate},
    };

    #[test]
    fn abas_por_status_e_todos() {
        let entry = |status| Entry { list: ListEntry { status, progress: 1, score: None }, ..Default::default() };
        let entries = [entry(Status::Current), entry(Status::Current), entry(Status::Paused)];
        assert_eq!(tab_rows(&entries, status_of(0)), [0, 1, 2]);
        assert_eq!(tab_rows(&entries, status_of(1)), [0, 1]);
        assert_eq!(tab_rows(&entries, Some(Status::Paused)), [2]);
    }

    #[test]
    fn textos_da_lista() {
        let mut e = Entry {
            anime: Anime { id: 1, episodes: Some(12), ..Default::default() },
            list: ListEntry { status: Status::Current, progress: 5, score: Some(8.5) },
            ..Default::default()
        };
        let utc = chrono::Utc;
        assert_eq!(progress_text(&e), "5 de 12 · nota 8,5");
        assert_eq!(date_text(&e, 2026, &utc), None);
        e.anime.episodes = None;
        e.list.score = None;
        assert_eq!(progress_text(&e), "Episódio 5");
        e.list.progress = 0;
        assert_eq!(progress_text(&e), "Não começou");
        e.anime.start = Some(FuzzyDate { year: Some(2027), month: Some(1), day: Some(12) });
        assert_eq!(date_text(&e, 2026, &utc), None);
        e.anime.upcoming = true;
        assert_eq!(date_text(&e, 2026, &utc).as_deref(), Some("Estreia 12/01/2027"));
        e.anime.next_airing = Some(Airing { episode: 8, airing_at: 0 });
        assert_eq!(date_text(&e, 1970, &utc).as_deref(), Some("Ep 8 qui, 01/01 às 00:00"));

        let mut s = AnimeStats { count: 312, episodes_watched: 4210, minutes_watched: 68 * 1440 + 5, mean_score: 73.6 };
        assert_eq!(stats_text(&s), "312 animes · 4210 episódios · 68 dias · nota média 7,4");
        s.mean_score = 0.0;
        assert_eq!(stats_text(&s), "312 animes · 4210 episódios · 68 dias");
    }
}
