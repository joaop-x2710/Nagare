//! Primeira abertura: baixa o mpv. Faz o mesmo que `scripts/setup-mpv.ps1`.
use std::{
    fs,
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
const LAYOUT: u32 = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn marker() -> String {
    format!("{MPV_ID}+{LAYOUT}")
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
    let mpv = shared.net(fetch()).await?;
    install_from(&mpv, MPV_SHA256, dest)
}

async fn fetch() -> Result<Vec<u8>> {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    let response = http.get(MPV_URL).send().await?.error_for_status()?;
    Ok(response.bytes().await.with_context(|| format!("baixando {MPV_URL}"))?.to_vec())
}

fn install_from(mpv: &[u8], mpv_sha256: &str, dest: &Path) -> Result<()> {
    let got = format!("{:x}", Sha256::digest(mpv));
    if got != mpv_sha256 {
        bail!("SHA-256 do mpv não confere (esperado {mpv_sha256}, veio {got})");
    }
    let tmp = sibling(dest, ".tmp");
    let scratch = sibling(dest, ".dl");
    for dir in [&tmp, &scratch] {
        let _ = fs::remove_dir_all(dir);
    }
    let result = build(mpv, dest, &tmp, &scratch);
    let _ = fs::remove_dir_all(&scratch);
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

fn build(mpv: &[u8], dest: &Path, tmp: &Path, scratch: &Path) -> Result<()> {
    fs::create_dir_all(tmp)?;
    fs::create_dir_all(scratch)?;
    let archive = scratch.join("mpv.7z");
    fs::write(&archive, mpv)?;
    extract(&archive, tmp)?;
    if !tmp.join("mpv.exe").exists() {
        bail!("mpv.exe não apareceu depois de extrair");
    }
    fs::write(tmp.join(".nagare-mpv"), marker())?;
    if dest.exists() {
        fs::remove_dir_all(dest).context("apagando o mpv antigo")?;
    }
    fs::rename(tmp, dest).context("movendo o mpv para o lugar")
}

/// Só o mpv.exe: o que mais ele carrega já vem com o Windows e com o driver de vídeo.
fn extract(archive: &Path, into: &Path) -> Result<()> {
    let tar = Path::new(&std::env::var_os("SystemRoot").context("SystemRoot")?).join("System32").join("tar.exe");
    let out = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .arg("mpv.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("rodando tar.exe")?;
    if !out.status.success() {
        bail!("tar.exe falhou ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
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
        let err = install_from(b"lixo", MPV_SHA256, &dest).unwrap_err();
        assert!(err.to_string().contains("SHA-256"), "{err}");
        assert!(!sibling(&dest, ".tmp").exists() && !dest.exists());
    }

    #[test]
    #[ignore = "baixa uns 35 MB"]
    fn instala_de_verdade() {
        let dest = std::env::temp_dir().join("nagare-mpv-install-test");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let start = std::time::Instant::now();
        let result = rt.block_on(fetch()).and_then(|mpv| {
            println!("download: {} bytes em {:?}", mpv.len(), start.elapsed());
            install_from(&mpv, MPV_SHA256, &dest)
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
