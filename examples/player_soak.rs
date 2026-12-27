// Teste longo do player: GPUI + Host + mpv --wid, redimensionando a cada 2 s e pausando pelo IPC.
// Uso: cargo run --release --example player_soak -- <video> [segundos=660]
// Mede: janela do mpv fora do retângulo do host por mais de 1 s, IsHungAppWindow do mpv, time-pos parado,
// latência do IPC e da fila do GPUI (WM_NULL). No fim sai com process::exit: o job object tem que matar o mpv.
#[allow(dead_code)]
#[path = "../src/player/mod.rs"]
mod player;

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Bounds, Context, Window, WindowBounds, WindowOptions, canvas, div, prelude::*, px, rgb, size};
use player::{host::Host, mpv::Mpv};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Soak {
    host: Rc<Host>,
    _mpv: Arc<Mpv>,
}

impl Render for Soak {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(px(40.)).flex_none().bg(rgb(0x202030)))
            .child(
                div().flex_1().bg(rgb(0xff00ff)).child(
                    canvas(
                        move |b: Bounds<gpui::Pixels>, window, _| {
                            let s = window.scale_factor();
                            let p = |v: gpui::Pixels| (f32::from(v) * s).round() as i32;
                            host.set_bounds(p(b.origin.x), p(b.origin.y), p(b.size.width), p(b.size.height));
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                ),
            )
    }
}

fn rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    r
}

#[derive(Default)]
struct Stats {
    samples: u64,
    mismatch_max: Duration,
    mismatch_over_1s: u32,
    hung_episodes: u32,
    hung_total: Duration,
    hung_max: Duration,
    stall_max: Duration,
    ipc_max: Duration,
    gpui_max: Duration,
    gpui_timeouts: u32,
    resizes: u32,
    pause_cycles: u32,
    toggles_ok: u32,
    lost_toggles: u32,
}

fn monitor(gpui: isize, host: isize, mpv: Arc<Mpv>, secs: u64) {
    let (gpui, host) = (HWND(gpui as *mut _), HWND(host as *mut _));
    let start = Instant::now();
    let sizes = [(700, 420), (1400, 900), (960, 580), (1200, 700), (800, 500), (1100, 800)];
    let mut st = Stats::default();
    let (mut next_resize, mut next_pause, mut next_ipc, mut next_print) = (start, start, start, start);
    let (mut mismatch_since, mut hung_since): (Option<Instant>, Option<Instant>) = (None, None);
    let (mut last_pos, mut pos_changed) = (None::<f64>, Instant::now());
    while start.elapsed() < Duration::from_secs(secs) {
        let now = Instant::now();
        let mpv_win = unsafe { GetWindow(host, GW_CHILD) }.ok();
        if let Some(m) = mpv_win {
            st.samples += 1;
            let (a, b) = (rect(host), rect(m));
            match (a == b, mismatch_since) {
                (false, None) => mismatch_since = Some(now),
                (true, Some(t)) => {
                    let d = now - t;
                    st.mismatch_max = st.mismatch_max.max(d);
                    if d > Duration::from_secs(1) {
                        st.mismatch_over_1s += 1;
                        eprintln!("soak {:>4}s: mpv fora do host por {d:?}", start.elapsed().as_secs());
                    }
                    mismatch_since = None;
                }
                _ => {}
            }
            let hung = unsafe { IsHungAppWindow(m) }.as_bool();
            match (hung, hung_since) {
                (true, None) => {
                    hung_since = Some(now);
                    st.hung_episodes += 1;
                    eprintln!("soak {:>4}s: IsHungAppWindow(mpv) = true", start.elapsed().as_secs());
                }
                (false, Some(t)) => {
                    let d = now - t;
                    st.hung_total += d;
                    st.hung_max = st.hung_max.max(d);
                    eprintln!("soak {:>4}s: mpv voltou depois de {d:?}", start.elapsed().as_secs());
                    hung_since = None;
                }
                _ => {}
            }
        }
        if now >= next_ipc {
            next_ipc = now + Duration::from_millis(250);
            let t = Instant::now();
            let _ = mpv.command(&["get_property", "time-pos"]);
            st.ipc_max = st.ipc_max.max(t.elapsed());
            let pos = mpv.state().time;
            if pos != last_pos {
                (last_pos, pos_changed) = (pos, now);
            }
            st.stall_max = st.stall_max.max(now - pos_changed);
            let t = Instant::now();
            let ok = unsafe { SendMessageTimeoutW(gpui, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 5000, None) };
            st.gpui_max = st.gpui_max.max(t.elapsed());
            if ok.0 == 0 {
                st.gpui_timeouts += 1;
            }
        }
        if now >= next_resize {
            next_resize = now + Duration::from_secs(2);
            let (w, h) = sizes[st.resizes as usize % sizes.len()];
            st.resizes += 1;
            unsafe {
                if st.resizes % 15 == 0 {
                    let _ = ShowWindowAsync(gpui, SW_MAXIMIZE);
                } else if st.resizes % 15 == 1 && st.resizes > 1 {
                    let _ = ShowWindowAsync(gpui, SW_RESTORE);
                } else {
                    let _ = SetWindowPos(gpui, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
        }
        // Pausa e volta pelo IPC, conferindo o estado que chega pelos eventos.
        if now >= next_pause {
            next_pause = now + Duration::from_secs(5);
            st.pause_cycles += 1;
            for want in [true, false] {
                mpv.send(&["set", "pause", if want { "yes" } else { "no" }]);
                std::thread::sleep(Duration::from_millis(250));
                if mpv.state().pause == want {
                    st.toggles_ok += 1;
                } else {
                    st.lost_toggles += 1;
                }
            }
            // Pausa legítima de ~250 ms não conta como time-pos parado.
            pos_changed = Instant::now();
        }
        if now >= next_print {
            next_print = now + Duration::from_secs(30);
            eprintln!(
                "soak {:>4}s: amostras {} | fora do host max {:?} (>1s: {}) | hung {} (max {:?}) | time-pos parado max {:?} | ipc max {:?} | gpui max {:?} | resizes {} | ciclos {} | toggles ok {} perdidos {} | host {:?}",
                start.elapsed().as_secs(), st.samples, st.mismatch_max, st.mismatch_over_1s, st.hung_episodes, st.hung_max,
                st.stall_max, st.ipc_max, st.gpui_max, st.resizes, st.pause_cycles, st.toggles_ok, st.lost_toggles, rect(host)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(t) = mismatch_since {
        st.mismatch_max = st.mismatch_max.max(t.elapsed());
    }
    println!(
        "SOAK {}s amostras={} mismatch_max={:?} mismatch_over_1s={} hung_episodes={} hung_total={:?} hung_max={:?} stall_max={:?} ipc_max={:?} gpui_max={:?} gpui_timeouts={} resizes={} pause_cycles={} toggles_ok={} lost_toggles={} still_hung={}",
        secs, st.samples, st.mismatch_max, st.mismatch_over_1s, st.hung_episodes, st.hung_total, st.hung_max, st.stall_max,
        st.ipc_max, st.gpui_max, st.gpui_timeouts, st.resizes, st.pause_cycles, st.toggles_ok, st.lost_toggles, hung_since.is_some()
    );
    std::process::exit(0);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let video = args.next().expect("uso: player_soak <video> [segundos]");
    let secs: u64 = args.next().map_or(660, |s| s.parse().unwrap());
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(960.), px(580.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |window, cx| {
                let RawWindowHandle::Win32(h) = window.window_handle().unwrap().as_raw() else { unreachable!() };
                let gpui = h.hwnd.get();
                let host = Host::new(HWND(gpui as *mut _)).unwrap();
                host.show(true);
                let exe = concat!(env!("CARGO_MANIFEST_DIR"), "/mpv/mpv.exe");
                let data = std::env::temp_dir().join("nagare-soak");
                let mpv = player::Player::new(exe.into(), host.hwnd().0 as isize, &data).open().unwrap();
                mpv.command(&["set", "loop-file", "inf"]).unwrap();
                mpv.load(&video, "soak", None).unwrap();
                let (m, hh) = (mpv.clone(), host.hwnd().0 as isize);
                std::thread::spawn(move || monitor(gpui, hh, m, secs));
                cx.new(|_| Soak { host: Rc::new(host), _mpv: mpv })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
