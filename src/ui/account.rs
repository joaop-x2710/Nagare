use gpui::{App, Context, Entity, Subscription, Task, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};

use crate::{
    anilist::{self, AuthError, Token},
    app::Shared,
    ui,
};

const KEY: &str = "nagare:anilist";
const USER: &str = "anilist";

/// O token salvo, lido de novo a cada pedido.
pub(crate) fn read_token(cx: &App) -> impl Future<Output = Result<Token, AuthError>> + use<> {
    let read = cx.read_credentials(KEY);
    async move {
        match read.await {
            Ok(Some((_, bytes))) => std::str::from_utf8(&bytes).ok().and_then(Token::parse).ok_or(AuthError::Invalid),
            Ok(None) => Err(AuthError::Invalid),
            Err(e) => Err(AuthError::Other(format!("Não consegui ler o login salvo: {e}"))),
        }
    }
}

enum State {
    Checking,
    Disconnected,
    Connected(String),
    /// Há login salvo, mas não deu pra conferir.
    Unverified(String),
}

/// Seção da conta do AniList na tela Configurações.
pub struct AccountView {
    shared: Shared,
    input: Entity<InputState>,
    state: State,
    pending: Option<Task<()>>,
    _sub: Subscription,
}

impl AccountView {
    pub fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Cole aqui o código que o AniList mostrar"));
        let _sub = cx.subscribe_in(&input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.connect(window, cx);
            }
        });
        let mut view = AccountView { shared, input, state: State::Checking, pending: None, _sub };
        view.load(window, cx);
        view
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = State::Checking;
        let shared = self.shared.clone();
        let read = cx.read_credentials(KEY);
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let state = match read.await {
                Ok(None) => State::Disconnected,
                Err(e) => State::Unverified(format!("Não consegui ler o login salvo: {e}")),
                Ok(Some((_, bytes))) => {
                    let checked = match std::str::from_utf8(&bytes).ok().and_then(Token::parse) {
                        Some(token) => {
                            let http = shared.http.clone();
                            shared.net(async move { anilist::viewer(&http, &token).await }).await
                        }
                        None => Err(AuthError::Invalid),
                    };
                    match checked {
                        Ok(viewer) => State::Connected(viewer.name),
                        Err(AuthError::Other(msg)) => State::Unverified(msg),
                        Err(AuthError::Invalid) => {
                            let Ok(delete) = cx.update(|_, cx| cx.delete_credentials(KEY)) else { return };
                            // Se não apagar, a próxima abertura da tela tenta de novo.
                            let _ = delete.await;
                            let _ = cx.update(|window, cx| ui::toast("O login do AniList venceu. Entre de novo.", window, cx));
                            State::Disconnected
                        }
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.state = state;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Disconnected) {
            return;
        }
        let Some(token) = Token::parse(&self.input.read(cx).value()) else {
            ui::toast("Isso não parece o código do AniList. Copie o código inteiro da página.", window, cx);
            return;
        };
        self.state = State::Checking;
        let shared = self.shared.clone();
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let http = shared.http.clone();
            let (token, checked) = shared
                .net(async move {
                    let checked = anilist::viewer(&http, &token).await;
                    (token, checked)
                })
                .await;
            let saved = match checked {
                Ok(viewer) => {
                    let Ok(write) = cx.update(|_, cx| cx.write_credentials(KEY, USER, token.bytes())) else { return };
                    write.await.map(|()| viewer.name).map_err(|e| format!("Não consegui salvar o login: {e}"))
                }
                Err(AuthError::Invalid) => Err("O AniList não aceitou esse código. Gere outro e tente de novo.".to_string()),
                Err(AuthError::Other(msg)) => Err(msg),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match saved {
                    Ok(name) => {
                        this.input.update(cx, |i, cx| i.set_value("", window, cx));
                        this.state = State::Connected(name);
                    }
                    Err(msg) => {
                        ui::toast(msg, window, cx);
                        this.state = State::Disconnected;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, State::Checking) {
            return;
        }
        let previous = std::mem::replace(&mut self.state, State::Checking);
        let delete = cx.delete_credentials(KEY);
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let deleted = delete.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match deleted {
                    Ok(()) => this.state = State::Disconnected,
                    Err(e) => {
                        ui::toast(format!("Não consegui sair: {e}"), window, cx);
                        this.state = previous;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for AccountView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_fg = cx.theme().muted_foreground;
        let sign_out = || Button::new("sair").ghost().label("Sair").on_click(cx.listener(|this, _, window, cx| this.sign_out(window, cx)));
        let body = match &self.state {
            State::Checking => div().text_sm().text_color(muted_fg).child("Conferindo a conta..."),
            State::Disconnected => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(Button::new("entrar").label("Entrar com o AniList").on_click(|_, _, cx| cx.open_url(&anilist::authorize_url())))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().w(px(360.)).child(Input::new(&self.input)))
                        .child(Button::new("conectar").label("Conectar").on_click(cx.listener(|this, _, window, cx| this.connect(window, cx)))),
                )
                .child(div().text_sm().text_color(muted_fg).child(
                    "O código fica guardado no Gerenciador de Credenciais do Windows e dá acesso à sua conta. Não mostre para ninguém.",
                )),
            State::Connected(name) => div().flex().items_center().gap_2().child(format!("Conectado como {name}")).child(sign_out()),
            State::Unverified(msg) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child(msg.clone()))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("tentar").label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| this.load(window, cx))))
                        .child(sign_out()),
                ),
        };
        div().flex().flex_col().gap_2().child(div().child("Conta do AniList")).child(body)
    }
}
