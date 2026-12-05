use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui::{
    Context, Entity, Image, ImageFormat, ObjectFit, RenderImage, SharedString, Subscription, Task, WeakEntity,
    Window, div, img, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};

use crate::{
    app::{Nagare, Shared},
    meta::Anime,
};

pub struct SearchView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    input: Entity<InputState>,
    results: Vec<Anime>,
    /// Capas já decodificadas, só as da busca atual. O GPUI não guarda cópia de `RenderImage`
    /// (só o sprite no atlas), então soltar daqui + `drop_image` libera tudo.
    covers: HashMap<String, Arc<RenderImage>>,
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
        SearchView { shared, root, input, results: Vec::new(), covers: HashMap::new(), status: None, pending: None, _sub }
    }

    fn search(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        if q.is_empty() {
            self.pending = None;
            self.results.clear();
            for (_, cover) in self.covers.drain() {
                cx.drop_image(cover, Some(window));
            }
            self.status = None;
            cx.notify();
            return;
        }
        let shared = self.shared.clone();
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let http = shared.http.clone();
            let r = shared.net(async move { crate::meta::search_anime(&http, &q).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match r {
                    Ok(list) => {
                        this.status = list.is_empty().then(|| "Nada encontrado.".into());
                        let keep: HashSet<&str> = list.iter().map(|a| a.cover.as_str()).collect();
                        for (_, cover) in this.covers.extract_if(|url, _| !keep.contains(url.as_str())) {
                            cx.drop_image(cover, Some(window));
                        }
                        this.results = list;
                        this.load_covers(cx);
                    }
                    Err(e) => this.status = Some(e.to_string().into()),
                }
                cx.notify();
            });
        }));
    }

    fn load_covers(&mut self, cx: &mut Context<Self>) {
        for a in &self.results {
            if a.cover.is_empty() || self.covers.contains_key(&a.cover) {
                continue;
            }
            let (http, url) = (self.shared.http.clone(), a.cover.clone());
            let bytes = self.shared.net(async move { http.get(&url).send().await?.error_for_status()?.bytes().await });
            let (url, svg) = (a.cover.clone(), cx.svg_renderer());
            cx.spawn(async move |this, cx| {
                // Capa é enfeite: se falhar, o card fica só com o fundo.
                let Ok(bytes) = bytes.await else { return };
                let format = if bytes.starts_with(b"\x89PNG") {
                    ImageFormat::Png
                } else if bytes.starts_with(b"RIFF") {
                    ImageFormat::Webp
                } else {
                    ImageFormat::Jpeg
                };
                // Decodifica aqui (não pelo `img(Arc<Image>)`): o cache de assets do GPUI nunca solta o que decodifica.
                let decoded = cx
                    .background_executor()
                    .spawn(async move { Image::from_bytes(format, bytes.to_vec()).to_image_data(svg) })
                    .await;
                let Ok(image) = decoded else { return };
                let _ = this.update(cx, |this, cx| {
                    // chegou depois de uma busca nova: não fica guardada
                    if this.results.iter().any(|a| a.cover == url) {
                        this.covers.insert(url, image);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

impl Render for SearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted;
        let muted_fg = cx.theme().muted_foreground;
        let cards = self.results.iter().enumerate().map(|(i, a)| {
            let cover = self.covers.get(&a.cover).cloned();
            div()
                .id(("anime", i))
                .w(px(160.))
                .flex()
                .flex_col()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(anime) = this.results.get(i).cloned() else { return };
                    let _ = this.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
                }))
                .child(
                    div()
                        .w_full()
                        .h(px(226.))
                        .rounded_md()
                        .overflow_hidden()
                        .bg(muted)
                        .children(cover.map(|c| img(c).size_full().object_fit(ObjectFit::Cover))),
                )
                .child(div().text_sm().line_clamp(2).child(a.title.clone()))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(480.)).child(Input::new(&self.input).cleanable(true)))
                    .child(Button::new("grupos").ghost().label("Grupos").on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.root.update(cx, |root, cx| root.open_groups(window, cx));
                    })))
                    .child(Button::new("config").ghost().label("Configurações").on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.root.update(cx, |root, cx| root.open_settings(window, cx));
                    }))),
            )
            .children(self.status.clone().map(|s| div().text_color(muted_fg).child(s)))
            .child(
                div()
                    .id("resultados")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(div().flex().flex_wrap().gap_5().children(cards)),
            )
    }
}
