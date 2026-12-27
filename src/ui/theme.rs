use gpui::{Anchor, App, Global, Hsla, Pixels, Rgba, black, px, transparent_black, white};
use gpui_component::{Theme, ThemeMode, oklch};

use crate::db::Db;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fundo {
    #[default]
    Escuro,
    Preto,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cor {
    #[default]
    Sakura,
    Ceu,
    Lavanda,
}

impl Fundo {
    pub const ALL: [Fundo; 2] = [Fundo::Escuro, Fundo::Preto];

    pub fn key(self) -> &'static str {
        match self {
            Fundo::Escuro => "escuro",
            Fundo::Preto => "preto",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Fundo::Escuro => "Escuro",
            Fundo::Preto => "Preto (OLED)",
        }
    }
}

impl Cor {
    pub const ALL: [Cor; 3] = [Cor::Sakura, Cor::Ceu, Cor::Lavanda];

    pub fn key(self) -> &'static str {
        match self {
            Cor::Sakura => "sakura",
            Cor::Ceu => "ceu",
            Cor::Lavanda => "lavanda",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Cor::Sakura => "Sakura",
            Cor::Ceu => "Céu",
            Cor::Lavanda => "Lavanda",
        }
    }

    pub fn accent(self) -> Hsla {
        match self {
            Cor::Sakura => oklch(0.81, 0.11, 358.),
            Cor::Ceu => oklch(0.79, 0.115, 232.),
            Cor::Lavanda => oklch(0.78, 0.105, 292.),
        }
    }

    fn hue(self) -> f32 {
        match self {
            Cor::Sakura => 335.,
            Cor::Ceu => 250.,
            Cor::Lavanda => 285.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Prefs {
    pub fundo: Fundo,
    pub cor: Cor,
}

impl Prefs {
    pub fn load(db: &Db) -> Prefs {
        let (fundo, cor) = (db.setting("fundo"), db.setting("cor"));
        Prefs {
            fundo: Fundo::ALL.into_iter().find(|f| fundo.as_deref() == Some(f.key())).unwrap_or_default(),
            cor: Cor::ALL.into_iter().find(|c| cor.as_deref() == Some(c.key())).unwrap_or_default(),
        }
    }

    pub fn save(self, db: &Db) -> anyhow::Result<()> {
        db.set_setting("fundo", self.fundo.key())?;
        db.set_setting("cor", self.cor.key())
    }
}

#[derive(Clone, Copy)]
pub struct Paleta {
    pub prefs: Prefs,
    pub moldura: Hsla,
    pub painel: Hsla,
    pub cartao: Hsla,
    pub alto: Hsla,
    pub linha: Hsla,
    pub contorno: Hsla,
    pub texto: Hsla,
    pub suave: Hsla,
    pub escuro: Hsla,
    pub acento: Hsla,
    pub acento_fraco: Hsla,
}

impl Global for Paleta {}

impl Paleta {
    pub fn get(cx: &App) -> Paleta {
        *cx.global::<Paleta>()
    }

    pub fn new(prefs: Prefs) -> Paleta {
        let h = prefs.cor.hue();
        let acento = prefs.cor.accent();
        let dark = Paleta {
            prefs,
            moldura: oklch(0.19, 0.013, h),
            painel: oklch(0.225, 0.016, h),
            cartao: oklch(0.268, 0.02, h),
            alto: oklch(0.33, 0.025, h),
            linha: white().opacity(0.08),
            contorno: transparent_black(),
            texto: oklch(0.965, 0.005, h),
            suave: oklch(0.77, 0.018, h),
            escuro: oklch(0.2, 0.02, h),
            acento,
            acento_fraco: acento.opacity(0.16),
        };
        match prefs.fundo {
            Fundo::Escuro => dark,
            Fundo::Preto => Paleta {
                moldura: black(),
                painel: black(),
                cartao: hex(0x0e0e10),
                alto: hex(0x1f1f23),
                linha: white().opacity(0.13),
                contorno: white().opacity(0.09),
                texto: hex(0xececef),
                suave: hex(0xa2a2ab),
                ..dark
            },
        }
    }
}

fn hex(v: u32) -> Hsla {
    gpui::rgb(v).into()
}

pub fn tinta(cor: Option<&str>) -> Hsla {
    let (c, h) = tom(cor);
    oklch(0.33, c.min(0.035), h)
}

pub fn luz(cor: Option<&str>) -> Hsla {
    let (c, h) = tom(cor);
    oklch(0.83, c.min(0.13), h)
}

fn tom(cor: Option<&str>) -> (f32, f32) {
    let rgb = cor
        .and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok())
        .unwrap_or(0x5d9fd6);
    let (_, c, h) = to_oklch(gpui::rgb(rgb));
    (c, h)
}

fn to_oklch(c: Rgba) -> (f32, f32, f32) {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (lin(c.r), lin(c.g), lin(c.b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let light = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    (light, a.hypot(b), b.atan2(a).to_degrees())
}

/// O texto grande de monitor grande só vale com a janela larga: nela estreita, a barra não cabe.
pub fn font_size(monitor: f32, window: f32) -> Pixels {
    px((16. + (monitor - 1920.) / 320.).clamp(15., 18.).min((window / 87.).floor().max(16.)))
}

/// Com o player aberto o fundo do `Root` some, para o vídeo aparecer por baixo.
pub fn see_through(on: bool, cx: &mut App) {
    let color = if on { transparent_black() } else { Paleta::get(cx).painel };
    Theme::global_mut(cx).tokens.background = color.into();
}

pub fn apply(prefs: Prefs, cx: &mut App) {
    let p = Paleta::new(prefs);
    cx.set_global(p);
    Theme::update(cx, |t| {
        t.mode = ThemeMode::Dark;
        t.font_family = "Figtree".into();
        t.background = p.painel;
        t.foreground = p.texto;
        t.popover = p.cartao;
        t.popover_foreground = p.texto;
        t.radius = px(16.);
        t.border = p.linha;
        t.input = p.linha;
        t.primary = p.acento;
        t.primary_hover = p.acento.opacity(0.9);
        t.primary_active = p.acento.opacity(0.8);
        t.primary_foreground = p.escuro;
        t.button_primary = p.acento;
        t.button_primary_hover = p.acento.opacity(0.9);
        t.button_primary_active = p.acento.opacity(0.8);
        t.button_primary_foreground = p.escuro;
        t.secondary = p.alto;
        t.secondary_foreground = p.texto;
        t.muted = p.cartao;
        t.muted_foreground = p.suave;
        t.accent = p.alto;
        t.accent_foreground = p.texto;
        t.ring = p.texto;
        t.caret = p.texto;
        t.selection = p.acento_fraco;
        t.colors.list = p.painel;
        t.list_hover = p.cartao;
        t.list_active = p.alto;
        t.list_active_border = p.acento;
        t.slider_bar = p.acento;
        t.slider_thumb = p.texto;
        t.tab_bar = p.moldura;
        t.tab_active = p.alto;
        t.tab_active_foreground = p.texto;
        t.tab_foreground = p.suave;
        t.scrollbar = transparent_black();
        t.scrollbar_thumb = p.alto;
        t.notification.placement = Anchor::BottomCenter;
        t.notification.max_items = 2;
        t.notification.margins.bottom = px(32.);
        t.notification.width = px(448.);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb8(c: Hsla) -> [u8; 3] {
        let c = Rgba::from(c);
        [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
    }

    #[test]
    fn oklch_vira_a_cor_certa() {
        assert_eq!(rgb8(oklch(1., 0., 0.)), [255, 255, 255]);
        assert_eq!(rgb8(oklch(0.62796, 0.25768, 29.234)), [255, 0, 0]);
        let (l, c, h) = to_oklch(gpui::rgb(0xff0000));
        assert!((l - 0.62796).abs() < 1e-3 && (c - 0.25768).abs() < 1e-3 && (h - 29.234).abs() < 0.1, "{l} {c} {h}");
    }

    #[test]
    fn preferencias_padrao_desconhecido_e_ida_e_volta() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        assert_eq!(Prefs::load(&db), Prefs { fundo: Fundo::Escuro, cor: Cor::Sakura });
        db.set_setting("fundo", "rosa").unwrap();
        db.set_setting("cor", "").unwrap();
        assert_eq!(Prefs::load(&db), Prefs::default());
        for fundo in Fundo::ALL {
            for cor in Cor::ALL {
                Prefs { fundo, cor }.save(&db).unwrap();
                assert_eq!(Prefs::load(&db), Prefs { fundo, cor });
            }
        }
    }

    #[test]
    fn texto_base_entre_15_e_18() {
        for (monitor, size) in [(1280., 15.), (1600., 15.), (1920., 16.), (2560., 18.), (3840., 18.)] {
            assert_eq!(font_size(monitor, monitor), px(size), "{monitor}");
        }
        for (window, size) in [(960., 16.), (1391., 16.), (1479., 17.), (1584., 18.)] {
            assert_eq!(font_size(2560., window), px(size), "{window}");
        }
        assert_eq!(font_size(1280., 960.), px(15.));
    }
}
