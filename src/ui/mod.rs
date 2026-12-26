pub mod account;
pub mod episodes;
pub mod groups;
pub mod library;
pub mod player_view;
pub mod search;
pub mod settings;

use std::{future::Future, sync::Arc};

use gpui::{App, Image, ImageFormat, RenderImage, SharedString, Window};
use gpui_component::{WindowExt as _, notification::Notification};

use crate::app::Shared;

/// Baixa e decodifica uma capa. Capa é enfeite: falha vira `None`.
pub fn fetch_cover(shared: &Shared, url: String, cx: &App) -> impl Future<Output = Option<Arc<RenderImage>>> + use<> {
    let http = shared.http.clone();
    let bytes = shared.net(async move { http.get(&url).send().await?.error_for_status()?.bytes().await });
    let (svg, executor) = (cx.svg_renderer(), cx.background_executor().clone());
    async move {
        let bytes = bytes.await.ok()?;
        let format = if bytes.starts_with(b"\x89PNG") {
            ImageFormat::Png
        } else if bytes.starts_with(b"RIFF") {
            ImageFormat::Webp
        } else {
            ImageFormat::Jpeg
        };
        // Decodifica aqui (não pelo `img(Arc<Image>)`): o cache de assets do GPUI nunca solta o que decodifica.
        executor.spawn(async move { Image::from_bytes(format, bytes.to_vec()).to_image_data(svg) }).await.ok()
    }
}

/// Aviso curto no canto da janela (erros de banco, mpv que não abriu...).
pub fn toast(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(msg), cx);
}

pub fn toast_info(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::info(msg), cx);
}

pub fn toast_ok(msg: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(msg), cx);
}
