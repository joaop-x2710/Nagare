use gpui::{Context, Entity, Subscription, WeakEntity, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _, Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};

use crate::{
    app::{Nagare, Shared},
    ui,
};

/// Grupos liberados, em ordem de preferência. Só deles o Nagare baixa sem perguntar.
pub struct GroupsView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    groups: Vec<String>,
    input: Entity<InputState>,
    _sub: Subscription,
}

impl GroupsView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Adicionar grupo"));
        let _sub = cx.subscribe_in(&input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        });
        GroupsView { groups: shared.db.groups(), shared, root, input, _sub }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        if name.is_empty() || self.groups.iter().any(|g| g.eq_ignore_ascii_case(&name)) {
            return;
        }
        self.groups.push(name);
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.save(window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (db, groups) = (self.shared.db.clone(), self.groups.clone());
        let saved = cx.background_executor().spawn(async move { db.set_groups(&groups) });
        window
            .spawn(cx, async move |cx| {
                if let Err(e) = saved.await {
                    let _ = cx.update(|window, cx| ui::toast(format!("Não consegui salvar os grupos: {e}"), window, cx));
                }
            })
            .detach();
        cx.notify();
    }
}

impl Render for GroupsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (muted_fg, border) = (t.muted_foreground, t.border);
        let last = self.groups.len().saturating_sub(1);
        let empty = self.groups.is_empty();
        let rows = self.groups.iter().enumerate().map(|(i, g)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(div().w(px(32.)).text_color(muted_fg).child(format!("{}", i + 1)))
                .child(div().flex_1().child(g.clone()))
                .child(Button::new(("subir", i)).ghost().label("Subir").disabled(i == 0).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.groups.swap(i, i - 1);
                        this.save(window, cx);
                    },
                )))
                .child(Button::new(("descer", i)).ghost().label("Descer").disabled(i == last).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.groups.swap(i, i + 1);
                        this.save(window, cx);
                    },
                )))
                .child(Button::new(("remover", i)).ghost().label("Remover").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.groups.remove(i);
                        this.save(window, cx);
                    },
                )))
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
                    .items_center()
                    .gap_4()
                    .child(Button::new("voltar").ghost().label("Voltar").on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.root.update(cx, |root, cx| root.show_search(cx));
                    })))
                    .child(div().text_xl().child("Grupos liberados")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted_fg)
                    .child("O Nagare só baixa sozinho desses grupos, nessa ordem de preferência."),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(320.)).child(Input::new(&self.input)))
                    .child(Button::new("adicionar").label("Adicionar").on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))),
            )
            .child(div().id("grupos").flex_1().overflow_y_scroll().children(rows).when(empty, |d| {
                d.child(div().text_color(muted_fg).child(
                    "Nenhum grupo liberado. Adicione o grupo de release que você quer seguir; o Nagare só baixa sozinho dos grupos desta lista.",
                ))
            }))
    }
}
