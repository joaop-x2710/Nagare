use std::time::Duration;

use gpui::{Context, Entity, ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, rems};
use gpui_component::{
    ActiveTheme as _,
    input::{Input, InputEvent, InputState},
};

use crate::{
    app::{Nagare, Shared},
    meta::Anime,
    ui::{art, theme},
};

pub struct SearchView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    input: Entity<InputState>,
    results: Vec<Anime>,
    scroll: ScrollHandle,
    status: Option<SharedString>,
    // Trocar a tarefa cancela a anterior: é o debounce e descarta resposta de busca velha.
    pending: Option<Task<()>>,
    _sub: Subscription,
}

impl SearchView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar anime"));
        let _sub = cx.subscribe_in(&input, window, |this, input, ev, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let q = input.read(cx).value().trim().to_string();
                this.search(q, window, cx);
            }
        });
        SearchView { shared, root, input, results: Vec::new(), scroll: ScrollHandle::new(), status: None, pending: None, _sub }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub fn set_query(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_value(q.clone(), window, cx));
        self.search(q, window, cx);
    }

    fn search(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        if q.is_empty() {
            self.pending = None;
            self.results.clear();
            self.status = None;
            cx.notify();
            return;
        }
        let shared = self.shared.clone();
        // a demonstração guarda 2,5 s entre pedidos ao AniList
        let wait = Duration::from_millis(if shared.demo { 2500 } else { 400 });
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let http = shared.http.clone();
            let r = shared.net(async move { crate::meta::search_anime(&http, &q).await }).await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(list) => {
                        this.status = list.is_empty().then(|| "Nada encontrado.".into());
                        this.results = list;
                    }
                    Err(e) => this.status = Some(e.to_string().into()),
                }
                cx.notify();
            });
        }));
    }

}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_fg = cx.theme().muted_foreground;
        let art = self.shared.art.clone();
        let cards: Vec<_> = self
            .results
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let color = theme::tinta(a.color.as_deref());
                let cover = art::picture(&art, &a.cover, color, rems(10.), rems(14.), rems(0.875), window, cx);
                div()
                    .id(("anime", i))
                    .w(rems(10.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(anime) = this.results.get(i).cloned() else { return };
                        let _ = this.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
                    }))
                    .child(cover)
                    .child(div().text_sm().line_clamp(2).child(a.title.clone()))
            })
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(div().w(px(480.)).child(Input::new(&self.input).cleanable(true)))
            .children(self.status.clone().map(|s| div().text_color(muted_fg).child(s)))
            .child(
                div()
                    .id("resultados")
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().flex().flex_wrap().gap_5().children(cards)),
            )
    }
}
