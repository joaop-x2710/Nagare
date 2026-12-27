//! Receitas do Anime4K v4.0.1: qual usar em cada vídeo e os shaders embutidos.
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Auto,
    Original,
    Soft,
    Sharp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Recipe {
    Original,
    A,
    B,
    C,
    CA,
    AA,
}

#[derive(Clone, Copy, Debug, PartialEq)]
// por enquanto só a rede grande: a queda para as menores vem com a medição da placa
#[allow(dead_code)]
pub enum Net {
    Large,
    Medium,
    Small,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Auto, Mode::Original, Mode::Soft, Mode::Sharp];

    pub fn key(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Original => "original",
            Mode::Soft => "suave",
            Mode::Sharp => "nitido",
        }
    }

    pub fn from_key(key: Option<&str>) -> Mode {
        Mode::ALL.into_iter().find(|m| Some(m.key()) == key).unwrap_or(Mode::Auto)
    }
}

macro_rules! embed {
    ($($name:literal),+) => {
        [$(($name, include_str!(concat!("../../assets/shaders/", $name)))),+]
    };
}

const SHADERS: [(&str, &str); 15] = embed!(
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Restore_CNN_S.glsl",
    "Anime4K_Restore_CNN_M.glsl",
    "Anime4K_Restore_CNN_VL.glsl",
    "Anime4K_Restore_CNN_Soft_S.glsl",
    "Anime4K_Restore_CNN_Soft_M.glsl",
    "Anime4K_Restore_CNN_Soft_VL.glsl",
    "Anime4K_Upscale_CNN_x2_S.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
    "Anime4K_Upscale_CNN_x2_VL.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_S.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_M.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_VL.glsl"
);

const CLAMP: &str = "Anime4K_Clamp_Highlights.glsl";
const AD2: &str = "Anime4K_AutoDownscalePre_x2.glsl";
const AD4: &str = "Anime4K_AutoDownscalePre_x4.glsl";
const RESTORE: [&str; 3] = ["Anime4K_Restore_CNN_S.glsl", "Anime4K_Restore_CNN_M.glsl", "Anime4K_Restore_CNN_VL.glsl"];
const SOFT: [&str; 3] =
    ["Anime4K_Restore_CNN_Soft_S.glsl", "Anime4K_Restore_CNN_Soft_M.glsl", "Anime4K_Restore_CNN_Soft_VL.glsl"];
const UPSCALE: [&str; 3] =
    ["Anime4K_Upscale_CNN_x2_S.glsl", "Anime4K_Upscale_CNN_x2_M.glsl", "Anime4K_Upscale_CNN_x2_VL.glsl"];
const DENOISE: [&str; 3] = [
    "Anime4K_Upscale_Denoise_CNN_x2_S.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_M.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_VL.glsl",
];

/// A altura que o vídeo vale: a largura conta pra filme 1920x800 valer como 1080p.
pub fn class(width: u32, height: u32) -> u32 {
    height.max(width * 9 / 16)
}

/// A escolha do "Automático", pelo tamanho e pelo ano do anime.
pub fn auto(width: u32, height: u32, year: Option<i32>) -> Recipe {
    let old = year.is_some_and(|y| y < 2010);
    match class(width, height) {
        0..=576 if old => Recipe::AA,
        0..=576 => Recipe::CA,
        577..=720 if old => Recipe::A,
        577..=720 => Recipe::B,
        721..=1080 => Recipe::A,
        _ => Recipe::Original,
    }
}

pub fn recipe(mode: Mode, width: u32, height: u32, year: Option<i32>) -> Recipe {
    match mode {
        Mode::Auto => auto(width, height, year),
        Mode::Original => Recipe::Original,
        Mode::Soft => Recipe::B,
        Mode::Sharp => Recipe::A,
    }
}

/// Os shaders da receita, na ordem do mpv. `scale` é quanto o vídeo cresce na tela.
pub fn files(recipe: Recipe, net: Net, scale: f64) -> Vec<&'static str> {
    let single = scale < 2.0 || net == Net::Small;
    let recipe = match recipe {
        Recipe::AA if single => Recipe::A,
        Recipe::CA if single => Recipe::C,
        other => other,
    };
    let (big, small) = match net {
        Net::Large => (2, 1),
        Net::Medium => (1, 0),
        Net::Small => (0, 0),
    };
    let tail = [AD2, AD4, UPSCALE[small]];
    let mut list = match recipe {
        Recipe::Original => return Vec::new(),
        Recipe::A => [&[CLAMP, RESTORE[big], UPSCALE[big]][..], &tail].concat(),
        Recipe::B => [&[CLAMP, SOFT[big], UPSCALE[big]][..], &tail].concat(),
        Recipe::C => [&[CLAMP, DENOISE[big]][..], &tail].concat(),
        Recipe::AA => [&[CLAMP, RESTORE[big], UPSCALE[big], RESTORE[small]][..], &tail].concat(),
        Recipe::CA => vec![CLAMP, DENOISE[big], AD2, AD4, RESTORE[small], UPSCALE[small]],
    };
    // na rede pequena o segundo Upscale S é o mesmo arquivo do primeiro, e o mpv não repete
    let mut seen = Vec::new();
    list.retain(|f| {
        let new = !seen.contains(f);
        seen.push(*f);
        new
    });
    list
}

/// Grava em `dir` os shaders que faltam ou diferem.
pub fn install(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for (name, source) in SHADERS {
        let path = dir.join(name);
        if fs::read(&path).map_or(true, |found| found != source.as_bytes()) {
            fs::write(path, source)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(list: Vec<&str>) -> Vec<String> {
        list.iter().map(|f| f.trim_start_matches("Anime4K_").trim_end_matches(".glsl").to_string()).collect()
    }

    #[test]
    fn automatico() {
        use Recipe::*;
        for (w, h, old, new) in [
            (640, 480, AA, CA),
            (1024, 576, AA, CA),
            (960, 720, A, B),
            (1280, 720, A, B),
            (1440, 1080, A, A),
            (1920, 800, A, A),
            (1920, 1080, A, A),
            (2560, 1440, Original, Original),
            (3840, 2160, Original, Original),
        ] {
            assert_eq!((auto(w, h, Some(2009)), auto(w, h, Some(2010)), auto(w, h, None)), (old, new, new), "{w}x{h}");
        }
        assert_eq!(recipe(Mode::Auto, 1280, 720, None), B);
        assert_eq!(recipe(Mode::Original, 640, 480, None), Original);
        assert_eq!(recipe(Mode::Soft, 3840, 2160, None), B);
        assert_eq!(recipe(Mode::Sharp, 640, 480, None), A);
    }

    #[test]
    fn modo_ida_e_volta() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_key(Some(mode.key())), mode);
        }
        assert_eq!((Mode::from_key(None), Mode::from_key(Some("x"))), (Mode::Auto, Mode::Auto));
    }

    #[test]
    fn listas() {
        assert_eq!(
            short(files(Recipe::CA, Net::Large, 2.0)),
            ["Clamp_Highlights", "Upscale_Denoise_CNN_x2_VL", "AutoDownscalePre_x2", "AutoDownscalePre_x4", "Restore_CNN_M", "Upscale_CNN_x2_M"]
        );
        assert_eq!(
            short(files(Recipe::AA, Net::Medium, 3.0)),
            ["Clamp_Highlights", "Restore_CNN_M", "Upscale_CNN_x2_M", "Restore_CNN_S", "AutoDownscalePre_x2", "AutoDownscalePre_x4", "Upscale_CNN_x2_S"]
        );
        assert_eq!(
            short(files(Recipe::B, Net::Small, 2.0)),
            ["Clamp_Highlights", "Restore_CNN_Soft_S", "Upscale_CNN_x2_S", "AutoDownscalePre_x2", "AutoDownscalePre_x4"]
        );
        for net in [Net::Large, Net::Medium] {
            assert_eq!(files(Recipe::AA, net, 1.9), files(Recipe::A, net, 1.9));
            assert_eq!(files(Recipe::CA, net, 1.9), files(Recipe::C, net, 1.9));
        }
        assert_eq!(files(Recipe::AA, Net::Small, 4.0), files(Recipe::A, Net::Small, 4.0));
        assert_eq!(files(Recipe::CA, Net::Small, 4.0), files(Recipe::C, Net::Small, 4.0));
    }

    #[test]
    fn toda_lista_e_valida() {
        use Recipe::*;
        for recipe in [Original, A, B, C, CA, AA] {
            for net in [Net::Large, Net::Medium, Net::Small] {
                for scale in [1.0, 2.0] {
                    let list = files(recipe, net, scale);
                    assert_eq!(list.is_empty(), recipe == Original);
                    assert!(list.first().is_none_or(|f| *f == CLAMP));
                    for (i, f) in list.iter().enumerate() {
                        assert!(SHADERS.iter().any(|(name, _)| name == f), "{f}");
                        assert!(!list[..i].contains(f), "{recipe:?} {net:?}: {f} repetido");
                    }
                }
            }
        }
    }

    #[test]
    fn install_repoe_o_que_difere() {
        let dir = std::env::temp_dir().join(format!("nagare-shaders-test-{}", std::process::id()));
        install(&dir).unwrap();
        fs::write(dir.join(CLAMP), "velho").unwrap();
        fs::remove_file(dir.join(AD2)).unwrap();
        install(&dir).unwrap();
        for (name, source) in SHADERS {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), source);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
