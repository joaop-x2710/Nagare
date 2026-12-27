// Segundo mpv, sem janela, que tira as miniaturas da linha do tempo. O endereço do stream nunca vai pra erro nem log.
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    io::{BufRead as _, BufReader, Write as _},
    os::windows::{
        io::{AsRawHandle as _, OwnedHandle},
        process::CommandExt as _,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
};

use anyhow::{Context as _, bail};
use gpui::RenderImage;
use image::Frame;
use serde_json::{Value, json};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::{AssignProcessToJobObject, TerminateJobObject},
        Threading::CREATE_SUSPENDED,
    },
};

use super::mpv::{connect, new_kill_on_close_job, resume};

const STEP: f64 = 5.;
const CAP: usize = 60;

pub fn slot(time: f64) -> u32 {
    (time.max(0.) / STEP) as u32
}

struct Cache<T> {
    images: BTreeMap<u32, T>,
    order: VecDeque<u32>,
    /// Saíram e ainda têm textura na GPU: a tela solta.
    dead: Vec<T>,
    version: u64,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { images: BTreeMap::new(), order: VecDeque::new(), dead: Vec::new(), version: 0 }
    }
}

impl<T: Clone> Cache<T> {
    fn put(&mut self, slot: u32, image: T) {
        match self.images.insert(slot, image) {
            Some(old) => self.dead.push(old),
            None => self.order.push_back(slot),
        }
        while self.order.len() > CAP {
            let old = self.order.pop_front().and_then(|s| self.images.remove(&s));
            self.dead.extend(old);
        }
        self.version += 1;
    }

    fn nearest(&self, slot: u32) -> Option<T> {
        let before = self.images.range(..=slot).next_back();
        let after = self.images.range(slot..).next();
        before.into_iter().chain(after).min_by_key(|(s, _)| s.abs_diff(slot)).map(|(_, image)| image.clone())
    }
}

type Shared = Arc<Mutex<Cache<Arc<RenderImage>>>>;

pub struct Thumbs {
    wanted: Sender<u32>,
    asked: Option<u32>,
    cache: Shared,
    closed: Arc<Mutex<bool>>,
    job: Arc<OwnedHandle>,
    #[cfg(test)]
    dir: PathBuf,
    #[cfg(test)]
    pid: Arc<AtomicU32>,
}

impl Thumbs {
    /// Não espera nada: o mpv sobe numa thread. Falhou, fica sem miniatura.
    pub fn new(exe: &Path, url: String) -> Option<Thumbs> {
        static OPENED: AtomicU32 = AtomicU32::new(0);
        let name = format!("nagare-mini-{}-{}", std::process::id(), OPENED.fetch_add(1, Relaxed));
        let job = Arc::new(new_kill_on_close_job().ok()?);
        let (wanted, rx) = channel();
        let cache = Shared::default();
        let closed = Arc::new(Mutex::new(false));
        let pid = Arc::new(AtomicU32::new(0));
        let dir = std::env::temp_dir().join(&name);
        let worker = Worker {
            exe: exe.to_owned(),
            url,
            pipe: format!(r"\\.\pipe\{name}"),
            dir: dir.clone(),
            job: job.clone(),
            closed: closed.clone(),
            cache: cache.clone(),
            pid: pid.clone(),
        };
        // shortcut: se o app morrer com o player aberto sobra uma pasta vazia no temporário
        std::thread::spawn(move || worker.run(rx));
        Some(Thumbs {
            wanted,
            asked: None,
            cache,
            closed,
            job,
            #[cfg(test)]
            dir,
            #[cfg(test)]
            pid,
        })
    }

    /// Só a última posição pedida é tirada.
    pub fn want(&mut self, time: f64) {
        let slot = slot(time);
        if self.asked != Some(slot) {
            self.asked = Some(slot);
            let _ = self.wanted.send(slot);
        }
    }

    pub fn nearest(&self, time: f64) -> Option<Arc<RenderImage>> {
        self.cache.lock().unwrap().nearest(slot(time))
    }

    pub fn version(&self) -> u64 {
        self.cache.lock().unwrap().version
    }

    pub fn take_dead(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.cache.lock().unwrap().dead)
    }

    /// Para soltar as texturas quando o arquivo vai embora.
    pub fn take_all(&self) -> Vec<Arc<RenderImage>> {
        let mut cache = self.cache.lock().unwrap();
        let mut all = std::mem::take(&mut cache.dead);
        all.extend(std::mem::take(&mut cache.images).into_values());
        cache.order.clear();
        all
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        let mut closed = self.closed.lock().unwrap();
        *closed = true;
        // a thread pode estar presa lendo o pipe: sem o processo a leitura termina
        unsafe {
            let _ = TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1);
        }
    }
}

struct Worker {
    exe: PathBuf,
    url: String,
    pipe: String,
    dir: PathBuf,
    job: Arc<OwnedHandle>,
    closed: Arc<Mutex<bool>>,
    cache: Shared,
    pid: Arc<AtomicU32>,
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Pipe {
    reader: BufReader<File>,
    writer: File,
    id: u64,
    restarted: bool,
}

impl Pipe {
    fn read(&mut self) -> anyhow::Result<Value> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            bail!("mpv fechou");
        }
        let v: Value = serde_json::from_str(&line)?;
        match v["event"].as_str() {
            Some("playback-restart") => self.restarted = true,
            Some("end-file") if v["reason"] == "error" => bail!("mpv não abriu"),
            _ => {}
        }
        Ok(v)
    }

    fn command(&mut self, args: &[&str]) -> anyhow::Result<()> {
        self.id += 1;
        self.writer.write_all(format!("{}\n", json!({ "command": args, "request_id": self.id })).as_bytes())?;
        loop {
            let v = self.read()?;
            if v["request_id"].as_u64() == Some(self.id) {
                return if v["error"] == "success" { Ok(()) } else { bail!("mpv recusou") };
            }
        }
    }

    fn wait_restart(&mut self) -> anyhow::Result<()> {
        while !self.restarted {
            self.read()?;
        }
        Ok(())
    }
}

impl Worker {
    fn run(self, wanted: Receiver<u32>) {
        let Ok(first) = wanted.recv() else { return };
        if std::fs::create_dir_all(&self.dir).is_ok() {
            let _ = self.serve(first, wanted);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn serve(&self, mut want: u32, wanted: Receiver<u32>) -> anyhow::Result<()> {
        let child = Command::new(&self.exe)
            .args([
                "--no-config",
                "--idle=yes",
                // sem isto um pulo até o fim descarrega o arquivo
                "--keep-open=yes",
                "--vo=null",
                "--ao=null",
                "--aid=no",
                "--sid=no",
                "--pause=yes",
                "--load-scripts=no",
                "--osc=no",
                "--ytdl=no",
                "--no-terminal",
                "--hwdec=no",
                "--vd-lavc-skiploopfilter=all",
                "--vd-lavc-fast",
                "--demuxer-max-bytes=8MiB",
                "--demuxer-readahead-secs=0",
                "--vf=scale=w=448:h=-2:flags=fast_bilinear,format=bgr24",
                "--screenshot-format=jpg",
                "--screenshot-jpeg-quality=85",
            ])
            .arg(format!("--input-ipc-server={}", self.pipe))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_SUSPENDED.0)
            .spawn()?;
        let mut child = Process(child);
        {
            // o `Drop` pode ter passado antes de o processo entrar no job
            let closed = self.closed.lock().unwrap();
            if *closed {
                return Ok(());
            }
            unsafe { AssignProcessToJobObject(HANDLE(self.job.as_raw_handle()), HANDLE(child.0.as_raw_handle())) }?;
        }
        self.pid.store(child.0.id(), Relaxed);
        resume(child.0.id())?;
        let writer = connect(&self.pipe, Some(&mut child.0))?;
        let mut mpv = Pipe { reader: BufReader::new(writer.try_clone()?), writer, id: 0, restarted: false };
        mpv.command(&["loadfile", &self.url])?;
        mpv.wait_restart()?;
        let shot = self.dir.join("quadro.jpg");
        let path = shot.to_str().context("pasta temporária")?;
        loop {
            want = wanted.try_iter().last().unwrap_or(want);
            if !self.cache.lock().unwrap().images.contains_key(&want) {
                mpv.restarted = false;
                mpv.command(&["seek", &(f64::from(want) * STEP).to_string(), "absolute+keyframes"])?;
                mpv.wait_restart()?;
                mpv.command(&["screenshot-to-file", path, "video"])?;
                let mut image = image::load_from_memory(&std::fs::read(&shot)?)?.into_rgba8();
                std::fs::remove_file(&shot)?;
                image.pixels_mut().for_each(|p| p.0.swap(0, 2));
                self.cache.lock().unwrap().put(want, Arc::new(RenderImage::new(vec![Frame::new(image)])));
            }
            want = wanted.recv()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::player::mpv::tests::{MPV_EXE, pid_alive, short_clip};

    #[test]
    fn guarda_so_as_ultimas_e_mostra_a_mais_perto() {
        assert_eq!([0., 4.9, 5., 61., -1.].map(slot), [0, 0, 1, 12, 0]);
        let mut cache = Cache::default();
        assert_eq!(cache.nearest(3), None);
        cache.put(2, 'a');
        cache.put(10, 'b');
        assert_eq!([0, 5, 7, 40].map(|s| cache.nearest(s)), [Some('a'), Some('a'), Some('b'), Some('b')]);
        for s in 100..100 + CAP as u32 {
            cache.put(s, 'c');
        }
        assert_eq!((cache.images.len(), cache.dead.as_slice()), (CAP, ['a', 'b'].as_slice()));
    }

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < end, "{what} não aconteceu em 10 s");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore]
    fn player_thumbs_take_a_frame_and_clean_up() {
        let mut thumbs = Thumbs::new(Path::new(MPV_EXE), short_clip("mini")).unwrap();
        thumbs.want(0.);
        wait("a miniatura", || thumbs.nearest(0.).is_some());
        let size = thumbs.nearest(0.).unwrap().size(0);
        assert_eq!((size.width.0, size.height.0), (448, 336));
        let (pid, dir) = (thumbs.pid.load(Relaxed), thumbs.dir.clone());
        assert!(pid_alive(pid) && dir.exists());
        drop(thumbs);
        wait("o fim do mpv e da pasta", || !pid_alive(pid) && !dir.exists());
    }

    #[test]
    #[ignore]
    fn player_thumbs_die_when_nagare_dies() {
        if std::env::var_os("NAGARE_THUMBS_CHILD").is_some() {
            let mut thumbs = Thumbs::new(Path::new(MPV_EXE), short_clip("mini-job")).unwrap();
            thumbs.want(0.);
            wait("a miniatura", || thumbs.nearest(0.).is_some());
            println!("MPV_PID={}", thumbs.pid.load(Relaxed));
            std::process::exit(0);
        }
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", "player::thumbs::tests::player_thumbs_die_when_nagare_dies"])
            .env("NAGARE_THUMBS_CHILD", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid: u32 = BufReader::new(owner.stdout.take().unwrap())
            .lines()
            .find_map(|l| l.ok()?.split_once("MPV_PID=")?.1.trim().parse().ok())
            .unwrap();
        owner.wait().unwrap();
        wait("o fim do mpv", || !pid_alive(pid));
    }
}
