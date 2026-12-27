// mpv.exe filho, controlado por JSON IPC no named pipe. A URL do load nunca vai pra log nem erro (tem senha da sessão).
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use serde_json::{Value, json};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

const IPC_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpvEvent {
    EndFile,
    /// O arquivo não abriu (ou quebrou no meio). `entry` é o número que o `load` devolveu.
    Failed { entry: i64, error: String },
    Shutdown,
}

/// O que o mpv contou pelos eventos. Zera a cada arquivo, menos o que é do player (pausa, volume, área).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub pause: bool,
    pub time: Option<f64>,
    pub duration: Option<f64>,
    pub volume: Option<f64>,
    pub mute: bool,
    /// paused-for-cache; `None` = o arquivo ainda está abrindo.
    pub waiting: Option<bool>,
    /// Até onde o vídeo já chegou, em segundos.
    pub cached: Option<f64>,
    pub chapters: Vec<Chapter>,
    pub tracks: Vec<Track>,
    pub dwidth: Option<i64>,
    pub dheight: Option<i64>,
    pub osd: Option<Osd>,
    pub fps: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub time: f64,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Sub,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: i64,
    pub kind: TrackKind,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<i64>,
    pub selected: bool,
}

/// Área do vídeo na janela do mpv: tamanho e margens pretas, em pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Osd {
    pub w: i64,
    pub h: i64,
    pub mt: i64,
    pub mb: i64,
    pub ml: i64,
    pub mr: i64,
}

pub fn has_sub_lang(tracks: &[Track], langs: &[&str]) -> bool {
    tracks.iter().any(|t| t.kind == TrackKind::Sub && t.lang.as_deref().is_some_and(|l| langs.contains(&l.to_lowercase().as_str())))
}

const OBSERVED: [&str; 13] = [
    "pause",
    "time-pos",
    "duration",
    "volume",
    "mute",
    "paused-for-cache",
    "demuxer-cache-time",
    "chapter-list",
    "track-list",
    "dwidth",
    "dheight",
    "osd-dimensions",
    "container-fps",
];

#[derive(Default)]
struct Watch {
    state: State,
    /// Entre o `load` e o `start-file` o que chega ainda é do arquivo anterior.
    stale: bool,
}

impl Watch {
    fn reset(&mut self) {
        let old = std::mem::take(&mut self.state);
        self.state = State { pause: old.pause, volume: old.volume, mute: old.mute, osd: old.osd, ..State::default() };
    }

    fn apply(&mut self, name: &str, data: &Value) {
        if self.stale && !matches!(name, "pause" | "volume" | "mute" | "osd-dimensions") {
            return;
        }
        let s = &mut self.state;
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let list = || data.as_array().map(Vec::as_slice).unwrap_or_default();
        match name {
            "pause" => s.pause = data.as_bool().unwrap_or(false),
            "time-pos" => s.time = data.as_f64(),
            "duration" => s.duration = data.as_f64(),
            "volume" => s.volume = data.as_f64(),
            "mute" => s.mute = data.as_bool().unwrap_or(false),
            "paused-for-cache" => s.waiting = data.as_bool(),
            "demuxer-cache-time" => s.cached = data.as_f64(),
            "chapter-list" => {
                s.chapters = list()
                    .iter()
                    .filter_map(|c| Some(Chapter { time: c["time"].as_f64()?, title: text(&c["title"]).unwrap_or_default() }))
                    .collect()
            }
            "track-list" => {
                s.tracks = list()
                    .iter()
                    .filter_map(|t| {
                        let kind = match t["type"].as_str()? {
                            "audio" => TrackKind::Audio,
                            "sub" => TrackKind::Sub,
                            _ => return None,
                        };
                        Some(Track {
                            id: t["id"].as_i64()?,
                            kind,
                            lang: text(&t["lang"]),
                            title: text(&t["title"]),
                            codec: text(&t["codec"]),
                            channels: t["demux-channel-count"].as_i64(),
                            selected: t["selected"] == true,
                        })
                    })
                    .collect()
            }
            "dwidth" => s.dwidth = data.as_i64(),
            "dheight" => s.dheight = data.as_i64(),
            "osd-dimensions" => {
                let n = |k: &str| data[k].as_i64();
                s.osd = (|| Some(Osd { w: n("w")?, h: n("h")?, mt: n("mt")?, mb: n("mb")?, ml: n("ml")?, mr: n("mr")? }))();
            }
            "container-fps" => s.fps = data.as_f64(),
            _ => {}
        }
    }
}

/// Quem escuta os eventos; `None` = o mpv já fechou.
type Listeners = Arc<Mutex<Option<Vec<Sender<MpvEvent>>>>>;

/// Todas as chamadas (menos `events`) esperam o mpv por até 2 s: não chamar na thread do GPUI.
pub struct Mpv {
    child: Child,
    // Conexão só de comandos (eventos desligados nela).
    ipc: Ipc,
    listeners: Listeners,
    watch: Arc<Mutex<Watch>>,
    // Fecha por último (Drop dos campos): KILL_ON_JOB_CLOSE derruba o que o mpv tiver aberto.
    _job: OwnedHandle,
}

type Request = (u64, String, Sender<Result<Value, String>>);

struct Ipc {
    tx: Sender<Request>,
    next_id: AtomicU64,
}

impl Ipc {
    // Uma thread só escreve e lê: no handle síncrono, um ReadFile pendente trava o WriteFile de outra thread.
    // Se o mpv travar, a thread fica presa no read e quem pediu sai pelo timeout.
    fn new(mut reader: impl BufRead + Send + 'static, mut writer: impl Write + Send + 'static) -> Ipc {
        let (tx, rx) = channel::<Request>();
        std::thread::spawn(move || {
            let mut line = String::new();
            for (id, req, reply) in rx {
                if writer.write_all(req.as_bytes()).is_err() {
                    return;
                }
                let res = loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {
                            if let Some(res) = parse_response(&line, id) {
                                break res;
                            }
                        }
                    }
                };
                // Quem pediu pode ter desistido (timeout): a resposta atrasada só é descartada.
                let _ = reply.send(res);
            }
        });
        Ipc { tx, next_id: AtomicU64::new(1) }
    }

    fn request(&self, args: &[&str]) -> anyhow::Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = channel();
        self.tx
            .send((id, request_line(args, id), reply))
            .map_err(|_| anyhow!("mpv fechou o IPC"))?;
        match rx.recv_timeout(IPC_TIMEOUT) {
            Ok(res) => res.map_err(|e| anyhow!("mpv {}: {e}", args.first().unwrap_or(&""))),
            Err(RecvTimeoutError::Timeout) => bail!("O mpv não respondeu"),
            Err(RecvTimeoutError::Disconnected) => bail!("mpv fechou o IPC"),
        }
    }

    /// Entra na mesma fila do `request` e não espera: a resposta é descartada.
    fn send(&self, args: &[&str]) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send((id, request_line(args, id), channel().0));
    }
}

impl Mpv {
    /// `wid` 0 = janela própria do mpv (testes). `data` = onde os shaders compilados ficam guardados.
    pub fn spawn(mpv_exe: &Path, wid: isize, pipe: &str, data: &Path) -> anyhow::Result<Mpv> {
        let job = new_kill_on_close_job()?;
        let mut cmd = Command::new(mpv_exe);
        if wid != 0 {
            cmd.arg(format!("--wid={wid}"));
        }
        let mut shader_cache = std::ffi::OsString::from("--gpu-shader-cache-dir=");
        shader_cache.push(data.join("shader-cache"));
        let mut child = cmd
            .args([
                "--no-config",
                "--profile=high-quality",
                "--idle=yes",
                "--force-window=yes",
                "--vo=gpu-next",
                "--gpu-api=d3d11",
                "--hwdec=auto-safe",
                "--load-scripts=no",
                "--osc=no",
                "--ytdl=no",
                "--load-stats-overlay=no",
                "--load-console=no",
                "--load-select=no",
                "--load-positioning=no",
                "--load-commands=no",
                "--load-auto-profiles=no",
                "--osd-level=0",
                "--osd-bar=no",
                "--input-builtin-bindings=no",
                "--input-vo-keyboard=no",
                "--input-cursor=no",
                "--input-builtin-dragging=no",
                "--input-builtin-drag-and-drop=no",
                "--cursor-autohide=no",
                // o resume é só do banco do Nagare
                "--save-position-on-quit=no",
                "--resume-playback=no",
                "--no-terminal",
                "--cache=yes",
                "--cache-secs=300",
                "--demuxer-max-bytes=400MiB",
                "--demuxer-max-back-bytes=100MiB",
                "--stream-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
                "--volume-max=100",
                "--alang=ja,jpn,jp",
                "--slang=pt-BR,pt,por,pob,en,eng",
                "--sub-font=Trebuchet MS",
                "--sub-bold=yes",
                "--sub-font-size=44",
                "--sub-color=#FFFFFFFF",
                "--sub-outline-size=4",
                "--sub-outline-color=#FF000000",
                "--sub-shadow-offset=2",
                "--sub-back-color=#FF000000",
                "--sub-margin-y=30",
                // as teclas de mídia chegam ao mpv pelo Windows mesmo sem foco
                "--input-conf=memory://PLAYPAUSE cycle pause\nPLAYONLY set pause no\nPAUSEONLY set pause yes\n",
            ])
            .arg(shader_cache)
            .arg(format!("--input-ipc-server={pipe}"))
            // O mpv imprime "Playing: <url>"; nada dele pode chegar no nosso stdout/stderr.
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Nasce suspenso e só roda depois de entrar no job: nada que ele abra escapa do job.
            .creation_flags(CREATE_SUSPENDED.0)
            .spawn()
            .with_context(|| format!("abrindo {}", mpv_exe.display()))?;
        let pid = child.id();
        let setup = unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle())) }
            .context("job object do mpv")
            .and_then(|()| resume(pid))
            .and_then(|()| connect(pipe, Some(&mut child)))
            .and_then(|f| Ok((BufReader::new(f.try_clone()?), f, connect_events(pipe)?)));
        let (reader, writer, events) = match setup {
            Ok(rw) => rw,
            Err(e) => {
                let _ = child.kill();
                return Err(e);
            }
        };
        let listeners: Listeners = Arc::new(Mutex::new(Some(Vec::new())));
        let l = listeners.clone();
        let watch = Arc::new(Mutex::new(Watch::default()));
        let w = watch.clone();
        let mut again = events.try_clone()?;
        // escreve pela mesma thread que lê: no handle síncrono não há leitura pendente nessa hora
        std::thread::spawn(move || broadcast(BufReader::new(events), &l, &w, || { let _ = again.write_all(observe_lines(true).as_bytes()); }));
        let mpv = Mpv { child, ipc: Ipc::new(reader, writer), listeners, watch, _job: job };
        mpv.command(&["disable_event", "all"])?;
        Ok(mpv)
    }

    /// Manda um comando e espera a resposta com o mesmo `request_id` por até 2 s. Erro nunca inclui os argumentos.
    pub fn command(&self, args: &[&str]) -> anyhow::Result<Value> {
        self.ipc.request(args)
    }

    /// Como `command`, sem esperar: para a thread da tela. A ordem das chamadas é mantida.
    pub fn send(&self, args: &[&str]) {
        self.ipc.send(args);
    }

    pub fn state(&self) -> State {
        self.watch.lock().unwrap().state.clone()
    }

    /// `start` em segundos; o resume vem do banco do Nagare, não do watch_later do mpv.
    pub fn load(&self, url: &str, title: &str, start: Option<f64>) -> anyhow::Result<i64> {
        {
            let mut watch = self.watch.lock().unwrap();
            watch.reset();
            watch.stale = true;
        }
        // mpv >= 0.38: o 3º argumento posicional é o índice, as opções vão no 4º.
        let loaded = self.command(&["loadfile", url, "replace", "-1", &load_options(title, start)]);
        if loaded.is_err() {
            self.watch.lock().unwrap().stale = false;
        }
        loaded.map(|v| v["playlist_entry_id"].as_i64().unwrap_or_default())
    }

    /// Só vê eventos de depois da chamada. Termina com `Shutdown`, também quando o mpv cai.
    pub fn events(&self) -> Receiver<MpvEvent> {
        let (tx, rx) = channel();
        match self.listeners.lock().unwrap().as_mut() {
            Some(l) => l.push(tx),
            None => {
                let _ = tx.send(MpvEvent::Shutdown);
            }
        }
        rx
    }

    pub fn responds(&self) -> bool {
        self.command(&["get_property", "pid"]).is_ok()
    }

    /// Derruba o processo mesmo que alguém ainda segure este `Mpv`.
    pub fn kill(&self) {
        unsafe {
            let _ = TerminateJobObject(HANDLE(self._job.as_raw_handle()), 1);
        }
    }
}
impl Drop for Mpv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn new_kill_on_close_job() -> anyhow::Result<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(None, None).context("CreateJobObjectW")?;
        let job = OwnedHandle::from_raw_handle(job.0);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            size_of_val(&info) as u32,
        )
        .context("SetInformationJobObject")?;
        Ok(job)
    }
}

// Processo recém-criado com CREATE_SUSPENDED tem uma thread só; acha pelo snapshot e solta.
pub(super) fn resume(pid: u32) -> anyhow::Result<()> {
    unsafe {
        let snap = OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?.0);
        let snap = HANDLE(snap.as_raw_handle());
        let mut te = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = Thread32First(snap, &mut te).is_ok();
        while more {
            if te.th32OwnerProcessID == pid {
                let thread = OwnedHandle::from_raw_handle(OpenThread(THREAD_SUSPEND_RESUME, false, te.th32ThreadID)?.0);
                if ResumeThread(HANDLE(thread.as_raw_handle())) == u32::MAX {
                    bail!("ResumeThread do mpv falhou");
                }
                return Ok(());
            }
            more = Thread32Next(snap, &mut te).is_ok();
        }
        bail!("thread do mpv não encontrada")
    }
}

// O pipe só existe depois que o mpv sobe, e entre uma conexão e outra pode vir ERROR_PIPE_BUSY: tenta por 5 s.
pub(super) fn connect(pipe: &str, mut child: Option<&mut Child>) -> anyhow::Result<File> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => return Ok(f),
            Err(e) if Instant::now() > end => bail!("IPC do mpv não abriu: {e}"),
            Err(_) => {}
        }
        if let Some(c) = child.as_deref_mut()
            && let Some(status) = c.try_wait()?
        {
            bail!("mpv saiu antes do IPC abrir ({status})");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn connect_events(pipe: &str) -> anyhow::Result<File> {
    let mut file = connect(pipe, None)?;
    file.write_all(observe_lines(false).as_bytes())?;
    Ok(file)
}

// Observar de novo faz o mpv mandar o valor atual mesmo que seja igual ao do arquivo anterior.
fn observe_lines(again: bool) -> String {
    let mut lines = String::new();
    for (id, name) in (1..).zip(OBSERVED) {
        if again {
            lines.push_str(&format!("{}\n", json!({ "command": ["unobserve_property", id] })));
        }
        lines.push_str(&format!("{}\n", json!({ "command": ["observe_property", id, name] })));
    }
    lines
}

fn broadcast(
    events: impl BufRead,
    listeners: &Mutex<Option<Vec<Sender<MpvEvent>>>>,
    watch: &Mutex<Watch>,
    mut observe_again: impl FnMut(),
) {
    for line in events.lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        match v["event"].as_str() {
            Some("property-change") => {
                if let Some(name) = v["name"].as_str() {
                    watch.lock().unwrap().apply(name, &v["data"]);
                }
            }
            Some("start-file") => {
                {
                    let mut watch = watch.lock().unwrap();
                    watch.stale = false;
                    watch.reset();
                }
                observe_again();
            }
            _ => match parse_event(&v) {
                Some(MpvEvent::Shutdown) => break,
                Some(ev) => {
                    if let Some(l) = listeners.lock().unwrap().as_mut() {
                        l.retain(|tx| tx.send(ev.clone()).is_ok());
                    }
                }
                None => {}
            },
        }
    }
    for tx in listeners.lock().unwrap().take().into_iter().flatten() {
        let _ = tx.send(MpvEvent::Shutdown);
    }
}

fn request_line(args: &[&str], id: u64) -> String {
    format!("{}\n", json!({ "command": args, "request_id": id }))
}

/// `None` = linha que não é a resposta desse `id` (evento ou resposta de outro pedido).
fn parse_response(line: &str, id: u64) -> Option<Result<Value, String>> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("request_id")?.as_u64()? != id {
        return None;
    }
    Some(match v["error"].as_str() {
        Some("success") => Ok(v.get("data").cloned().unwrap_or(Value::Null)),
        other => Err(other.unwrap_or("resposta sem error").to_owned()),
    })
}

// EndFile só no fim de verdade: "stop" (trocar de arquivo), "quit" e "error" não marcam episódio como terminado.
fn parse_event(v: &Value) -> Option<MpvEvent> {
    match v["event"].as_str()? {
        "end-file" if v["reason"] == "eof" => Some(MpvEvent::EndFile),
        "end-file" if v["reason"] == "error" => Some(MpvEvent::Failed {
            entry: v["playlist_entry_id"].as_i64().unwrap_or_default(),
            error: v["file_error"].as_str().unwrap_or_default().to_owned(),
        }),
        "shutdown" => Some(MpvEvent::Shutdown),
        _ => None,
    }
}

// %n% = valor com n bytes, sem parse: títulos de anime têm vírgula e "=".
fn load_options(title: &str, start: Option<f64>) -> String {
    let mut opts = format!("force-media-title=%{}%{title}", title.len());
    if let Some(s) = start {
        opts.push_str(&format!(",start={s}"));
    }
    opts
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn request_line_is_json_with_request_id() {
        let line = request_line(&["get_property", "time-pos"], 7);
        assert!(line.ends_with('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v, json!({ "command": ["get_property", "time-pos"], "request_id": 7 }));
    }

    #[test]
    fn parse_response_matches_id_and_error() {
        let ok = r#"{"data":8.708000,"request_id":2,"error":"success"}"#;
        assert_eq!(parse_response(ok, 2), Some(Ok(json!(8.708))));
        assert_eq!(parse_response(ok, 3), None);
        assert_eq!(parse_response(r#"{"request_id":4,"error":"success"}"#, 4), Some(Ok(Value::Null)));
        let err = r#"{"request_id":5,"error":"property unavailable"}"#;
        assert_eq!(parse_response(err, 5), Some(Err("property unavailable".into())));
        assert_eq!(parse_response(r#"{"event":"idle"}"#, 5), None);
        assert_eq!(parse_response("lixo", 5), None);
    }

    #[test]
    fn parse_event_only_eof_and_shutdown() {
        let event = |line: &str| parse_event(&serde_json::from_str(line).unwrap());
        assert_eq!(event(r#"{"event":"end-file","reason":"eof","playlist_entry_id":1}"#), Some(MpvEvent::EndFile));
        assert_eq!(event(r#"{"event":"end-file","reason":"stop"}"#), None);
        assert_eq!(event(r#"{"event":"shutdown"}"#), Some(MpvEvent::Shutdown));
        assert_eq!(
            event(r#"{"event":"end-file","reason":"error","playlist_entry_id":3,"file_error":"loading failed"}"#),
            Some(MpvEvent::Failed { entry: 3, error: "loading failed".into() })
        );
        assert_eq!(event(r#"{"event":"playback-restart"}"#), None);
        assert_eq!(event(r#"{"request_id":1,"error":"success"}"#), None);
    }

    #[test]
    fn state_follows_properties_and_resets_on_a_new_file() {
        let mut w = Watch::default();
        w.apply("pause", &json!(true));
        w.apply("volume", &json!(40.0));
        w.apply("time-pos", &json!(12.5));
        w.apply("chapter-list", &json!([{ "time": 0.0, "title": "Abertura" }, { "time": 90.0 }]));
        w.apply("track-list", &json!([
            { "id": 1, "type": "video" },
            { "id": 1, "type": "audio", "lang": "jpn", "codec": "aac", "demux-channel-count": 2, "selected": true },
            { "id": 1, "type": "sub", "lang": "POR", "external": false },
        ]));
        w.apply("osd-dimensions", &json!({ "w": 1600, "h": 900, "mt": 0, "mb": 0, "ml": 2, "mr": 2 }));
        assert_eq!(w.state.time, Some(12.5));
        assert_eq!(w.state.chapters.len(), 2);
        assert_eq!(w.state.tracks.len(), 2);
        assert!(has_sub_lang(&w.state.tracks, &["por"]) && !has_sub_lang(&w.state.tracks, &["jpn"]));
        w.apply("time-pos", &Value::Null);
        assert_eq!(w.state.time, None);
        w.apply("duration", &json!(100.0));
        w.reset();
        w.stale = true;
        // o que ainda é do arquivo anterior não entra
        w.apply("duration", &json!(100.0));
        assert_eq!((w.state.duration, w.state.tracks.len()), (None, 0));
        assert_eq!((w.state.pause, w.state.volume), (true, Some(40.0)));
        assert_eq!(w.state.osd.map(|o| (o.w, o.ml)), Some((1600, 2)));
    }

    #[test]
    fn load_options_quote_title_by_byte_length() {
        assert_eq!(load_options("Demo:Test, 2ª=temp", None), "force-media-title=%19%Demo:Test, 2ª=temp");
        assert_eq!(load_options("A", Some(83.5)), "force-media-title=%1%A,start=83.5");
    }

    #[test]
    fn ipc_skips_events_and_matches_reply_by_id() {
        let (r, mut w) = std::io::pipe().unwrap();
        w.write_all(b"{\"event\":\"idle\"}\n{\"request_id\":1,\"error\":\"success\",\"data\":5}\n").unwrap();
        let ipc = Ipc::new(BufReader::new(r), std::io::sink());
        assert_eq!(ipc.request(&["get_property", "volume"]).unwrap(), json!(5));
    }

    #[test]
    fn ipc_times_out_when_mpv_is_silent() {
        // Ponta de escrita aberta e muda: o read fica preso, como num mpv travado.
        let (r, _w) = std::io::pipe().unwrap();
        let ipc = Ipc::new(BufReader::new(r), std::io::sink());
        let t = Instant::now();
        let err = ipc.request(&["loadfile", "http://segredo"]).unwrap_err().to_string();
        assert_eq!(err, "O mpv não respondeu");
        assert!(t.elapsed() >= IPC_TIMEOUT);
        // O pedido seguinte também não trava: espera na fila e sai pelo timeout.
        assert_eq!(ipc.request(&["get_property", "pause"]).unwrap_err().to_string(), "O mpv não respondeu");
    }

    #[test]
    fn broadcast_reaches_every_listener_and_ends_with_shutdown() {
        let listeners = Mutex::new(Some(Vec::new()));
        let listen = || {
            let (tx, rx) = channel();
            listeners.lock().unwrap().as_mut().unwrap().push(tx);
            rx
        };
        let (a, b) = (listen(), listen());
        drop(listen());
        let (r, mut w) = std::io::pipe().unwrap();
        let watch = Mutex::new(Watch { stale: true, ..Watch::default() });
        let again = AtomicU64::new(0);
        std::thread::scope(|s| {
            s.spawn(|| broadcast(BufReader::new(r), &listeners, &watch, || { again.fetch_add(1, Ordering::Relaxed); }));
            w.write_all(b"{\"event\":\"start-file\"}\n{\"event\":\"property-change\",\"name\":\"duration\",\"data\":3.0}\n").unwrap();
            w.write_all(b"{\"event\":\"end-file\",\"reason\":\"eof\"}\n").unwrap();
            assert_eq!(a.recv_timeout(IPC_TIMEOUT), Ok(MpvEvent::EndFile));
            assert_eq!(b.recv_timeout(IPC_TIMEOUT), Ok(MpvEvent::EndFile));
            assert_eq!(listeners.lock().unwrap().as_ref().unwrap().len(), 2);
            drop(w);
        });
        assert_eq!((a.try_recv(), b.try_recv()), (Ok(MpvEvent::Shutdown), Ok(MpvEvent::Shutdown)));
        assert!(listeners.lock().unwrap().is_none());
        assert_eq!((again.load(Ordering::Relaxed), watch.lock().unwrap().state.duration), (1, Some(3.0)));
    }

    // Os testes abaixo precisam do mpv/ da Task 3 (scripts/setup-mpv.ps1).
    pub(in crate::player) const MPV_EXE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/mpv/mpv.exe");

    fn spawn(name: &str) -> Mpv {
        Mpv::spawn(Path::new(MPV_EXE), 0, &format!(r"\\.\pipe\nagare-test-{}-{name}", std::process::id()), &data_dir()).unwrap()
    }

    fn data_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nagare-test-{}-dados", std::process::id()))
    }

    fn next_event(events: &Receiver<MpvEvent>) -> MpvEvent {
        events.recv_timeout(Duration::from_secs(15)).unwrap()
    }

    fn wait_for(mpv: &Mpv, what: &str, ok: impl Fn(&State) -> bool) -> State {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let state = mpv.state();
            if ok(&state) {
                return state;
            }
            assert!(Instant::now() < end, "{what} não apareceu em 5 s: {state:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // Clipe de 3 s numa pasta só dele.
    pub(in crate::player) fn short_clip(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("nagare-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mkv");
        let ok = Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=duration=3:size=320x240:rate=30"])
            .arg(&path)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg falhou");
        path.display().to_string()
    }

    pub(in crate::player) fn pid_alive(pid: u32) -> bool {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }

    #[test]
    #[ignore]
    fn player_load_gives_time_pos() {
        let mpv = spawn("timepos");
        let clip = short_clip("timepos");
        mpv.load(&clip, "Teste, com vírgula", Some(1.0)).unwrap();
        let state = wait_for(&mpv, "time-pos", |s| s.time.is_some() && s.duration.is_some());
        assert!(state.time.unwrap() >= 0.9, "start ignorado: {:?}", state.time);
        assert_eq!(mpv.command(&["get_property", "media-title"]).unwrap(), json!("Teste, com vírgula"));
        assert_eq!(mpv.command(&["get_property", "current-gpu-context"]).unwrap(), json!("d3d11"));
        // o mesmo arquivo de novo: valores iguais aos de antes chegam outra vez
        mpv.load(&clip, "de novo", None).unwrap();
        wait_for(&mpv, "estado do 2º arquivo", |s| s.duration == Some(3.0) && s.dwidth == Some(320) && s.fps.is_some());
    }

    #[test]
    #[ignore]
    fn player_media_keys_only_pause_and_play() {
        let mpv = spawn("keys");
        mpv.command(&["set", "loop-file", "inf"]).unwrap();
        mpv.load(&short_clip("keys"), "teclas", None).unwrap();
        wait_for(&mpv, "vídeo", |s| s.time.is_some() && !s.pause);
        for (key, paused) in [("PLAYPAUSE", true), ("PLAYPAUSE", false), ("PAUSEONLY", true), ("PLAYONLY", false)] {
            mpv.command(&["keypress", key]).unwrap();
            wait_for(&mpv, key, |s| s.pause == paused);
        }
        for key in ["STOP", "NEXT", "q"] {
            mpv.command(&["keypress", key]).unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(mpv.responds() && mpv.state().time.is_some());
    }

    #[test]
    #[ignore]
    fn player_opens_another_mpv_after_a_crash() {
        let player = crate::player::Player::new(MPV_EXE.into(), 0, &data_dir());
        let first = player.open().unwrap();
        let events = first.events();
        let pid = first.child.id();
        assert_eq!(player.open().unwrap().child.id(), pid);
        first.kill();
        assert_eq!(next_event(&events), MpvEvent::Shutdown);
        assert_eq!(first.events().try_recv(), Ok(MpvEvent::Shutdown));
        let second = player.open().unwrap();
        assert_ne!(second.child.id(), pid);
        assert!(second.responds() && !pid_alive(pid));
    }

    #[test]
    #[ignore]
    fn player_drop_kills_process() {
        let mpv = spawn("drop");
        let pid = mpv.child.id();
        assert!(pid_alive(pid));
        drop(mpv);
        assert!(!pid_alive(pid), "mpv {pid} sobreviveu ao drop");
    }

    // Nagare morrendo sem Drop (crash, taskkill): só o job pode matar o mpv. wid=0, então o mpv não tem pai pra seguir.
    #[test]
    #[ignore]
    fn player_job_kills_mpv_when_nagare_dies() {
        if std::env::var_os("NAGARE_JOB_CHILD").is_some() {
            let mpv = spawn("job");
            println!("MPV_PID={}", mpv.child.id());
            std::process::exit(0);
        }
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", "player::mpv::tests::player_job_kills_mpv_when_nagare_dies"])
            .env("NAGARE_JOB_CHILD", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Lê só a linha do PID: um mpv sobrevivente herda o stdout do dono e o EOF nunca chegaria.
        let pid: u32 = BufReader::new(owner.stdout.take().unwrap())
            .lines()
            .find_map(|l| l.ok()?.strip_prefix("MPV_PID=")?.trim().parse().ok())
            .unwrap();
        owner.wait().unwrap();
        // O kill do job é assíncrono: o processo some em alguns ms, não na hora.
        let end = Instant::now() + Duration::from_secs(3);
        while pid_alive(pid) {
            assert!(Instant::now() < end, "mpv {pid} sobreviveu ao fim do processo dono");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    #[ignore]
    fn player_end_file_arrives() {
        let mpv = spawn("endfile");
        let events = mpv.events();
        mpv.load(&short_clip("endfile"), "fim", None).unwrap();
        assert_eq!(next_event(&events), MpvEvent::EndFile);
        drop(mpv);
        assert_eq!(next_event(&events), MpvEvent::Shutdown);
    }
}
