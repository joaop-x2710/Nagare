//! Primeira abertura: baixa o mpv e o portable_config do mpv-anime-build. Faz o mesmo que `scripts/setup-mpv.ps1`.
use std::{
    fs,
    io::{self, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::app::Shared;

const MPV_URL: &str = "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-x86_64-v3-20261111-git-bcde6b93cc.7z";
const MPV_SHA256: &str = "804e18a59dc556c00dacac17e2aa4e6ed9aedd6dd985783b22b62efabaab141e";
const MPV_ID: &str = "mpv-x86_64-v3-20261111-git-bcde6b93cc";
const ANIME_SHA: &str = "dfaf7df1305ae881232302ac012efb24db0aa324";
const LAYOUT: u32 = 1;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const FONTS: [&str; 7] = [
    "uosc_icons.otf",
    "uosc_textures.ttf",
    "Material-Design-Iconic-Font.ttf",
    "fluent-system-icons.ttf",
    "material-design-icons.ttf",
    "Pacifico.ttf",
    "Rosario.OTF",
];

const NAGARE_CONF: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/mpv-overlay/nagare.conf"));
const ANIME_MODE_CONF: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/mpv-overlay/script-opts/anime-mode.conf"));
const NAGARE_THUMBS_LUA: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/mpv-overlay/scripts/nagare-thumbs.lua"));

fn marker() -> String {
    format!("{MPV_ID}+{ANIME_SHA}+{LAYOUT}")
}

fn sibling(dest: &Path, suffix: &str) -> PathBuf {
    let mut name = dest.file_name().expect("nome da pasta").to_os_string();
    name.push(suffix);
    dest.with_file_name(name)
}

pub fn needs_install(dest: &Path) -> bool {
    !dest.join("mpv.exe").exists() || fs::read_to_string(dest.join(".nagare-mpv")).map_or(true, |m| m != marker())
}

pub async fn install(shared: &Shared, dest: &Path) -> Result<()> {
    let (mpv, anime) = shared.net(fetch()).await?;
    install_from(&mpv, MPV_SHA256, &anime, dest)
}

async fn fetch() -> Result<(Vec<u8>, Vec<u8>)> {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    let anime_url = format!("https://codeload.github.com/Chinna95P/mpv-anime-build/zip/{ANIME_SHA}");
    let mut out = Vec::new();
    for url in [MPV_URL, anime_url.as_str()] {
        let bytes = http.get(url).send().await?.error_for_status()?.bytes().await.with_context(|| format!("baixando {url}"))?;
        out.push(bytes.to_vec());
    }
    let anime = out.pop().expect("dois downloads");
    Ok((out.pop().expect("dois downloads"), anime))
}

fn install_from(mpv: &[u8], mpv_sha256: &str, anime: &[u8], dest: &Path) -> Result<()> {
    let got = format!("{:x}", Sha256::digest(mpv));
    if got != mpv_sha256 {
        bail!("SHA-256 do mpv não confere (esperado {mpv_sha256}, veio {got})");
    }
    let tmp = sibling(dest, ".tmp");
    let scratch = sibling(dest, ".dl");
    for dir in [&tmp, &scratch] {
        let _ = fs::remove_dir_all(dir);
    }
    let result = build(mpv, anime, dest, &tmp, &scratch);
    let _ = fs::remove_dir_all(&scratch);
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

fn build(mpv: &[u8], anime: &[u8], dest: &Path, tmp: &Path, scratch: &Path) -> Result<()> {
    fs::create_dir_all(tmp)?;
    fs::create_dir_all(scratch)?;
    let archive = scratch.join("mpv.7z");
    fs::write(&archive, mpv)?;
    extract(&archive, tmp)?;
    if !tmp.join("mpv.exe").exists() {
        bail!("mpv.exe não apareceu depois de extrair");
    }
    let archive = scratch.join("anime.zip");
    fs::write(&archive, anime)?;
    let src = scratch.join("anime");
    fs::create_dir_all(&src)?;
    extract(&archive, &src)?;
    let root = src.join(format!("mpv-anime-build-{ANIME_SHA}"));
    if !root.is_dir() {
        bail!("pasta mpv-anime-build-{ANIME_SHA} não apareceu depois de extrair");
    }
    build_config(&root, &tmp.join("portable_config"))?;
    fs::write(tmp.join(".nagare-mpv"), marker())?;
    if dest.exists() {
        fs::remove_dir_all(dest).context("apagando o mpv antigo")?;
    }
    fs::rename(tmp, dest).context("movendo o mpv para o lugar")
}

fn extract(archive: &Path, into: &Path) -> Result<()> {
    let tar = Path::new(&std::env::var_os("SystemRoot").context("SystemRoot")?).join("System32").join("tar.exe");
    let out = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("rodando tar.exe")?;
    if !out.status.success() {
        bail!("tar.exe falhou ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dst.join(&name))?;
        } else if !(lower.ends_with(".exe") || lower.starts_with("ziggy-") || lower == "update_check.lua") {
            fs::copy(entry.path(), dst.join(&name))?;
        }
    }
    Ok(())
}

fn build_config(src: &Path, config: &Path) -> io::Result<()> {
    fs::create_dir_all(config)?;
    for file in ["mpv.conf", "input.conf"] {
        fs::copy(src.join(file), config.join(file))?;
    }
    for dir in ["scripts", "script-opts", "script-modules", "shaders"] {
        copy_tree(&src.join(dir), &config.join(dir))?;
    }
    fs::create_dir_all(config.join("fonts"))?;
    for font in FONTS {
        let from = src.join("fonts").join(font);
        if from.exists() {
            fs::copy(from, config.join("fonts").join(font))?;
        }
    }
    fs::write(config.join("nagare.conf"), NAGARE_CONF)?;
    fs::write(config.join("script-opts").join("anime-mode.conf"), ANIME_MODE_CONF)?;
    fs::write(config.join("scripts").join("nagare-thumbs.lua"), NAGARE_THUMBS_LUA)?;
    let mut conf = fs::OpenOptions::new().append(true).open(config.join("mpv.conf"))?;
    conf.write_all(b"\r\n[default]\r\ninclude=~~/nagare.conf\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nagare-setup-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(root: &Path, rel: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, rel).unwrap();
    }

    fn names(root: &Path) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    #[test]
    fn monta_portable_config() {
        let src = temp("src");
        let config = temp("cfg").join("portable_config");
        put(&src, "mpv.conf");
        put(&src, "input.conf");
        put(&src, "scripts/a.lua");
        put(&src, "scripts/a.exe");
        put(&src, "scripts/uosc/bin/ziggy-linux");
        put(&src, "scripts/uosc/main.lua");
        put(&src, "scripts/update_check.lua");
        put(&src, "script-opts/uosc.conf");
        put(&src, "script-modules/m.lua");
        put(&src, "shaders/s.glsl");
        put(&src, "fonts/Pacifico.ttf");
        put(&src, "fonts/Outra.ttf");
        build_config(&src, &config).unwrap();
        assert_eq!(
            names(&config),
            [
                "fonts/Pacifico.ttf",
                "input.conf",
                "mpv.conf",
                "nagare.conf",
                "script-modules/m.lua",
                "script-opts/anime-mode.conf",
                "script-opts/uosc.conf",
                "scripts/a.lua",
                "scripts/nagare-thumbs.lua",
                "scripts/uosc/main.lua",
                "shaders/s.glsl",
            ]
        );
        let conf = fs::read(config.join("mpv.conf")).unwrap();
        assert_eq!(conf, b"mpv.conf\r\n[default]\r\ninclude=~~/nagare.conf\r\n");
    }

    #[test]
    fn marcador_decide_a_instalacao() {
        let dest = temp("marker");
        assert!(needs_install(&dest));
        fs::write(dest.join("mpv.exe"), "").unwrap();
        assert!(needs_install(&dest));
        fs::write(dest.join(".nagare-mpv"), "velho").unwrap();
        assert!(needs_install(&dest));
        fs::write(dest.join(".nagare-mpv"), marker()).unwrap();
        assert!(!needs_install(&dest));
        fs::remove_file(dest.join("mpv.exe")).unwrap();
        assert!(needs_install(&dest));
    }

    #[test]
    fn sha_errado_nao_extrai() {
        let dest = temp("sha").join("mpv");
        let err = install_from(b"lixo", MPV_SHA256, b"", &dest).unwrap_err();
        assert!(err.to_string().contains("SHA-256"), "{err}");
        assert!(!sibling(&dest, ".tmp").exists() && !dest.exists());
    }

    #[test]
    #[ignore = "baixa uns 70 MB"]
    fn instala_de_verdade() {
        let dest = std::env::temp_dir().join("nagare-mpv-install-test");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let start = std::time::Instant::now();
        let result = rt.block_on(fetch()).and_then(|(mpv, anime)| {
            println!("download: {:?}", start.elapsed());
            install_from(&mpv, MPV_SHA256, &anime, &dest)
        });
        println!("total: {:?}", start.elapsed());
        let ok = result.is_ok() && !needs_install(&dest);
        if std::env::var_os("NAGARE_KEEP").is_none() {
            let _ = fs::remove_dir_all(&dest);
        }
        result.unwrap();
        assert!(ok);
    }
}
