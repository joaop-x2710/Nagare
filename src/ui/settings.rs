use gpui::{Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _,
    button::Button,
    input::{Input, InputEvent, InputState},
    switch::Switch,
};

use crate::{
    app::Shared,
    cache,
    ui::{self, account::AccountView},
};

pub struct SettingsView {
    account: Entity<AccountView>,
    shared: Shared,
    input: Entity<InputState>,
    allow_upload: bool,
    aniskip: bool,
    _sub: Subscription,
}

impl SettingsView {
    pub fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let gb = shared.db.cache_cap_gb().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(gb));
        let _sub = cx.subscribe_in(&input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.save(window, cx);
            }
        });
        let allow_upload = shared.db.allow_upload();
        let aniskip = shared.db.aniskip();
        let account = cx.new(|cx| AccountView::new(shared.clone(), window, cx));
        SettingsView { account, shared, input, allow_upload, aniskip, _sub }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gb = match self.input.read(cx).value().trim().parse::<u64>() {
            Ok(gb) if (cache::MIN_GB..=cache::MAX_GB).contains(&gb) => gb,
            _ => {
                ui::toast("Digite um número de 1 a 500.", window, cx);
                return;
            }
        };
        let s = self.shared.clone();
        let saved = cx.background_executor().spawn(async move {
            s.db.set_cache_cap_gb(gb)?;
            if let Some(engine) = s.engine.get() {
                cache::sweep(&s.db, engine, cache::cap_bytes(gb));
            }
            anyhow::Ok(())
        });
        window
            .spawn(cx, async move |cx| {
                let res = saved.await;
                let _ = cx.update(|window, cx| match res {
                    Ok(()) => ui::toast(format!("Teto salvo: {gb} GB."), window, cx),
                    Err(e) => ui::toast(format!("Não consegui salvar o teto: {e}"), window, cx),
                });
            })
            .detach();
    }

    fn set_aniskip(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.aniskip = on;
        let db = self.shared.db.clone();
        let saved = cx.background_executor().spawn(async move { db.set_aniskip(on) });
        window
            .spawn(cx, async move |cx| {
                let res = saved.await;
                let _ = cx.update(|window, cx| match res {
                    Ok(()) => ui::toast("Salvo.", window, cx),
                    Err(e) => ui::toast(format!("Não consegui salvar: {e}"), window, cx),
                });
            })
            .detach();
        cx.notify();
    }

    fn set_upload(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.allow_upload = on;
        let db = self.shared.db.clone();
        let saved = cx.background_executor().spawn(async move { db.set_allow_upload(on) });
        window
            .spawn(cx, async move |cx| {
                let res = saved.await;
                let _ = cx.update(|window, cx| match res {
                    Ok(()) => ui::toast("Salvo. Vale na próxima abertura.", window, cx),
                    Err(e) => ui::toast(format!("Não consegui salvar: {e}"), window, cx),
                });
            })
            .detach();
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_fg = cx.theme().muted_foreground;
        div()
            .id("configuracoes")
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(div().text_xl().child("Configurações"))
            .child(self.account.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().child("Teto do cache de torrents (GB)"))
                    .child(div().w(px(120.)).child(Input::new(&self.input)))
                    .child(Button::new("salvar").label("Salvar").on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted_fg)
                    .child("Quando o cache passa disso, o Nagare apaga os torrents mais antigos. Vale de 1 a 500 GB."),
            )
            .child(
                Switch::new("upload")
                    .label("Compartilhar o que baixou (upload)")
                    .checked(self.allow_upload)
                    .on_click(cx.listener(|this, on: &bool, window, cx| this.set_upload(*on, window, cx))),
            )
            .child(div().text_sm().text_color(muted_fg).child(
                "Desligado por padrão. Ligado, o Nagare envia dados a outros usuários do torrent enquanto baixa, o que conta como distribuição. Vale na próxima vez que você abrir o app.",
            ))
            .child(
                Switch::new("aniskip")
                    .label("Pular abertura pela internet")
                    .checked(self.aniskip)
                    .on_click(cx.listener(|this, on: &bool, window, cx| this.set_aniskip(*on, window, cx))),
            )
            .child(div().text_sm().text_color(muted_fg).child(
                "Pergunta ao AniSkip onde começa e termina a abertura. O AniSkip fica sabendo qual episódio você abriu.",
            ))
            .child(div().text_xs().text_color(muted_fg).child("Dados do AniSkip, licença ODbL"))
            .child(div().mt_4().text_xs().text_color(muted_fg).child("Information courtesy of IMDb (https://www.imdb.com). Used with permission."))
    }
}
