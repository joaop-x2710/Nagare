pub mod host;
pub mod mpv;
pub mod quality;
pub mod subs;
pub mod thumbs;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

use anyhow::{Context as _, bail};

use mpv::Mpv;

/// O mpv do app: se ele cair ou travar, o próximo `open` sobe outro.
pub struct Player {
    pub exe: PathBuf,
    wid: isize,
    data: PathBuf,
    mpv: Mutex<Option<Arc<Mpv>>>,
}

impl Player {
    /// `wid` 0 = janela própria do mpv (testes).
    pub fn new(exe: PathBuf, wid: isize, data: &Path) -> Self {
        Player { exe, wid, data: data.to_owned(), mpv: Mutex::default() }
    }

    /// Bloqueia enquanto o mpv sobe: não chamar na thread do GPUI.
    pub fn open(&self) -> anyhow::Result<Arc<Mpv>> {
        let mut slot = self.mpv.lock().unwrap();
        if let Some(mpv) = slot.as_ref().filter(|m| m.responds()) {
            return Ok(mpv.clone());
        }
        if let Some(old) = slot.take() {
            old.kill();
        }
        if !self.exe.exists() {
            bail!("O player ainda não foi baixado. Reabra o Nagare com internet para baixar.");
        }
        static OPENED: AtomicU32 = AtomicU32::new(0);
        let pipe = format!(r"\\.\pipe\nagare-{}-{}", std::process::id(), OPENED.fetch_add(1, Relaxed));
        let mpv = Mpv::spawn(&self.exe, self.wid, &pipe, &self.data).context("O player não abriu")?;
        Ok(slot.insert(Arc::new(mpv)).clone())
    }

    /// O que já está aberto. Espera um `open` em curso: não chamar na thread do GPUI.
    pub fn current(&self) -> Option<Arc<Mpv>> {
        self.mpv.lock().unwrap().clone()
    }
}