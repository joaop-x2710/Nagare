// Janela Win32 filha (classe NagareVideoHost) dentro da janela do GPUI; o mpv desenha nela via --wid.
use std::sync::Once;

use anyhow::Context as _;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub struct Host {
    hwnd: HWND,
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Host {
    /// Nasce escondida; a UI chama `show(true)` ao abrir o player. Criar e derrubar na thread da UI.
    pub fn new(parent: HWND) -> anyhow::Result<Host> {
        static REGISTER: Once = Once::new();
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            REGISTER.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(host_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: w!("NagareVideoHost"),
                    hbrBackground: CreateSolidBrush(COLORREF(0)),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    ..Default::default()
                });
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("NagareVideoHost"),
                w!(""),
                // desabilitada: mouse e teclado vão para a janela do app, que desenha por cima
                WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(hinstance.into()),
                None,
            )
            .context("CreateWindowExW do host do vídeo")?;
            Ok(Host { hwnd })
        }
    }

    /// Pixels físicos, relativos à área cliente do pai.
    pub fn set_bounds(&self, x: i32, y: i32, w: i32, h: i32) {
        // ASYNCWINDOWPOS: pai e mpv em processos diferentes têm as filas de entrada ligadas; nunca esperar o mpv.
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Some com o cursor se ele está sobre a janela do app; o próximo movimento do mouse traz de volta.
    pub fn hide_cursor(&self) {
        unsafe {
            let (mut at, parent) = (POINT::default(), GetParent(self.hwnd));
            if GetCursorPos(&mut at).is_ok() && parent.is_ok_and(|p| WindowFromPoint(at) == p) {
                SetCursor(None);
            }
        }
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // DestroyWindow só funciona na thread que criou a janela (HWND não é Send, então é a da UI).
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
