use gpui::{App, Context, Entity, Subscription, Task, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};

use crate::{
    anilist::{self, AuthError, Token},
    app::Shared,
    session::Account,
    ui,
};

const KEY: &str = "nagare:anilist";
const USER: &str = "anilist";

fn outside_demo<T>(demo: bool, f: impl FnOnce() -> T) -> Option<T> {
    (!demo).then(f)
}

pub(crate) fn read_token(demo: bool, cx: &App) -> Option<impl Future<Output = Result<Option<Token>, AuthError>> + use<>> {
    let read = outside_demo(demo, || cx.read_credentials(KEY))?;
    Some(async move {
        match read.await {
            Ok(Some((_, bytes))) => std::str::from_utf8(&bytes).ok().and_then(Token::parse).map(Some).ok_or(AuthError::Invalid),
            Ok(None) => Ok(None),
            Err(e) => Err(AuthError::Other(format!("Não consegui ler o login salvo: {e}"))),
        }
    })
}

pub(crate) fn delete_token(demo: bool, cx: &App) -> Option<Task<anyhow::Result<()>>> {
    outside_demo(demo, || cx.delete_credentials(KEY))
}

/// Seção da conta do AniList na tela Configurações.
pub struct AccountView {
    shared: Shared,
    input: Entity<InputState>,
    connecting: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl AccountView {
    pub fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Cole aqui o código que o AniList mostrar"));
        let _subs = [
            cx.subscribe_in(&input, window, |this, _, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.connect(window, cx);
                }
            }),
            cx.observe(&shared.session, |_, _, cx| cx.notify()),
        ];
        AccountView { shared, input, connecting: None, _subs }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting.is_some() || !matches!(self.shared.session.read(cx).account, Account::SignedOut) {
            return;
        }
        if self.shared.demo {
            return ui::toast("Modo de demonstração: não dá pra entrar.", window, cx);
        }
        let Some(token) = Token::parse(&self.input.read(cx).value()) else {
            ui::toast("Isso não parece o código do AniList. Copie o código inteiro da página.", window, cx);
            return;
        };
        let shared = self.shared.clone();
        self.connecting = Some(cx.spawn_in(window, async move |this, cx| {
            let http = shared.http.clone();
            let (token, checked) = shared
                .net(async move {
                    let checked = anilist::viewer(&http, &token).await;
                    (token, checked)
                })
                .await;
            let saved = match checked {
                Ok(_) => {
                    let Ok(write) = cx.update(|_, cx| cx.write_credentials(KEY, USER, token.bytes())) else { return };
                    write.await.map_err(|e| format!("Não consegui salvar o login: {e}"))
                }
                Err(AuthError::Invalid) => Err("O AniList não aceitou esse código. Gere outro e tente de novo.".to_string()),
                Err(AuthError::Other(msg)) => Err(msg),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.connecting = None;
                match saved {
                    Ok(()) => {
                        this.input.update(cx, |i, cx| i.set_value("", window, cx));
                        let shared = this.shared.clone();
                        this.shared.session.update(cx, |s, cx| s.signed_in(&shared, window, cx));
                    }
                    Err(msg) => ui::toast(msg, window, cx),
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
        let sign_out = || {
            Button::new("sair").ghost().label("Sair").on_click(cx.listener(|this, _, window, cx| {
                let shared = this.shared.clone();
                this.shared.session.update(cx, |s, cx| s.sign_out(&shared, window, cx));
            }))
        };
        let checking = || div().text_sm().text_color(muted_fg).child("Conferindo a conta...");
        let body = match &self.shared.session.read(cx).account {
            Account::Loading => checking(),
            Account::SignedOut if self.connecting.is_some() => checking(),
            Account::SignedOut => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(Button::new("entrar").label("Entrar com o AniList").on_click(cx.listener(|this, _, window, cx| {
                    // o navegador abriria na tela de quem está usando o PC
                    if this.shared.demo {
                        return ui::toast("Modo de demonstração: não dá pra entrar.", window, cx);
                    }
                    cx.open_url(&anilist::authorize_url());
                })))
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
            Account::Ready(data) => div().flex().items_center().gap_2().child(format!("Conectado como {}", data.viewer.name)).child(sign_out()),
            Account::Failed(msg) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child(msg.clone()))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("tentar").label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| {
                            let shared = this.shared.clone();
                            this.shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
                        })))
                        .child(sign_out()),
                ),
        };
        div().flex().flex_col().gap_2().child(div().child("Conta do AniList")).child(body)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn demonstracao_nao_chama_quem_mexe_na_credencial() {
        assert!(super::outside_demo::<()>(true, || panic!("leu a credencial")).is_none());
        assert_eq!(super::outside_demo(false, || 1), Some(1));
    }
}
