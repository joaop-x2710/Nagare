use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime},
};

use gpui::{App, Context, Div, Entity, RenderImage, Rems, Window, div, img, prelude::*, transparent_black};
use image::{Frame, RgbaImage, imageops};
use sha2::{Digest as _, Sha256};
use tokio::{runtime::Runtime, sync::Semaphore};

use super::{shape, theme::Fundo};

const DISK_CAP: u64 = 300 * 1024 * 1024;
const MEMORY_CAP: usize = 256 * 1024 * 1024;
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
pub struct Blur {
    pub radius: f32,
    pub saturation: f32,
    pub brightness: f32,
}

impl Blur {
    pub fn backdrop(fundo: Fundo) -> Blur {
        match fundo {
            Fundo::Escuro => Blur { radius: 64., saturation: 1.5, brightness: 0.43 },
            Fundo::Preto => Blur { radius: 64., saturation: 1.4, brightness: 0.26 },
        }
    }

    pub const CARD: Blur = Blur { radius: 32., saturation: 1.3, brightness: 0.5 };
}

#[derive(Debug)]
pub enum Kind {
    Cover,
    Backdrop(Blur),
    Highlight { scene: String, blur: Blur },
    Card { covers: Vec<String> },
}

pub struct Request {
    pub url: String,
    pub kind: Kind,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

enum State {
    Loading,
    Ready(Arc<RenderImage>, usize),
    Failed(Instant),
}

struct Item {
    state: State,
    used: u64,
}

struct Net {
    http: reqwest::Client,
    rt: Arc<Runtime>,
    slots: Arc<Semaphore>,
    dir: PathBuf,
}

pub struct Art {
    net: Arc<Net>,
    items: HashMap<String, Item>,
    last: HashMap<String, String>,
    frame: u64,
}

impl Art {
    pub fn new(http: reqwest::Client, rt: Arc<Runtime>, data_dir: &Path) -> Art {
        let dir = data_dir.join("imagens");
        let _ = std::fs::create_dir_all(&dir);
        let net = Net { http, rt, slots: Arc::new(Semaphore::new(8)), dir };
        Art { net: Arc::new(net), items: HashMap::new(), last: HashMap::new(), frame: 0 }
    }

    pub fn sweep_disk(&self, cx: &mut App) {
        let dir = self.net.dir.clone();
        cx.background_executor()
            .spawn(async move {
                let Ok(read) = std::fs::read_dir(dir) else { return };
                let files = read
                    .flatten()
                    .filter_map(|f| {
                        let m = f.metadata().ok()?;
                        Some((f.path(), m.len(), m.modified().ok()?))
                    })
                    .collect();
                for path in disk_excess(files, DISK_CAP) {
                    let _ = std::fs::remove_file(path);
                }
            })
            .detach();
    }

    pub fn next_frame(&mut self) {
        self.frame += 1;
    }

    pub fn get(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if request.url.is_empty() || request.width < 1. || request.height < 1. {
            return None;
        }
        let (w, h) = pixel_size(request.width, request.height, window.scale_factor());
        let radius = request.radius * w as f32 / request.width;
        let base = format!("{} {:?}", request.url, request.kind);
        let key = format!("{base} {w}x{h} {radius:.1}");
        let frame = self.frame;
        let start = match self.items.get_mut(&key) {
            Some(item) => {
                item.used = frame;
                matches!(item.state, State::Failed(at) if at.elapsed() >= RETRY)
            }
            None => true,
        };
        if start {
            self.items.insert(key.clone(), Item { state: State::Loading, used: frame });
            self.load(key.clone(), request, w, h, radius, window, cx);
        }
        if let Some(Item { state: State::Ready(image, _), .. }) = self.items.get(&key) {
            let image = image.clone();
            self.last.insert(base, key);
            return Some(image);
        }
        let item = self.items.get_mut(self.last.get(&base)?)?;
        item.used = frame;
        match &item.state {
            State::Ready(image, _) => Some(image.clone()),
            _ => None,
        }
    }

    fn load(&self, key: String, request: Request, w: u32, h: u32, radius: f32, window: &mut Window, cx: &mut Context<Self>) {
        let net = self.net.clone();
        let task = cx.background_executor().spawn(async move { prepare(&net, request, w, h, radius).await });
        cx.spawn_in(window, async move |this, cx| {
            let image = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(item) = this.items.get_mut(&key) else { return };
                item.state = match image {
                    Some(image) => State::Ready(image, w as usize * h as usize * 4),
                    None => State::Failed(Instant::now()),
                };
                this.trim(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn trim(&mut self, window: &mut Window, cx: &mut App) {
        let ready = self.items.iter().filter_map(|(k, i)| match i.state {
            State::Ready(_, bytes) => Some((k.clone(), bytes, i.used)),
            _ => None,
        });
        for key in memory_excess(ready.collect(), MEMORY_CAP, self.frame) {
            if let Some(Item { state: State::Ready(image, _), .. }) = self.items.remove(&key) {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

pub fn picture(art: &Entity<Art>, url: &str, color: gpui::Hsla, width: Rems, height: Rems, radius: Rems, window: &mut Window, cx: &mut App) -> Div {
    let px = |r: Rems| f32::from(r.to_pixels(window.rem_size()));
    let request = Request { url: url.to_string(), kind: Kind::Cover, width: px(width), height: px(height), radius: px(radius) };
    let image = art.update(cx, |art, cx| art.get(request, window, cx));
    let frame = match &image {
        // A cor de fundo apareceria na borda suavizada da imagem.
        Some(_) => div(),
        None => shape::surface(radius, color, transparent_black(), None),
    };
    frame.flex_shrink_0().w(width).h(height).children(image.map(|i| img(i).size_full()))
}

fn pixel_size(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let w = ((width * scale).ceil() as u32).max(1).div_ceil(16) * 16;
    (w, ((height * w as f32 / width).round() as u32).max(1))
}

fn disk_excess(mut files: Vec<(PathBuf, u64, SystemTime)>, cap: u64) -> Vec<PathBuf> {
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.2);
    let mut remove = Vec::new();
    for (path, size, _) in files {
        if total <= cap {
            break;
        }
        total -= size;
        remove.push(path);
    }
    remove
}

fn memory_excess(mut items: Vec<(String, usize, u64)>, cap: usize, frame: u64) -> Vec<String> {
    let mut total: usize = items.iter().map(|i| i.1).sum();
    items.sort_by_key(|i| i.2);
    let mut remove = Vec::new();
    for (key, bytes, used) in items {
        if total <= cap || used >= frame {
            break;
        }
        total -= bytes;
        remove.push(key);
    }
    remove
}

async fn download(net: &Net, url: &str) -> Option<Vec<u8>> {
    let (http, slots, url) = (net.http.clone(), net.slots.clone(), url.to_string());
    let task = net.rt.spawn(async move {
        let _slot = slots.acquire_owned().await.ok()?;
        let bytes = http.get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
        Some(bytes.to_vec())
    });
    task.await.ok()?
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    Some(reader.decode().ok()?.into_rgba8())
}

async fn source(net: &Net, url: &str) -> Option<RgbaImage> {
    let path = net.dir.join(format!("{:x}", Sha256::digest(url.as_bytes())));
    if let Ok(bytes) = std::fs::read(&path) {
        if let Some(image) = decode(&bytes) {
            return Some(image);
        }
        let _ = std::fs::remove_file(&path);
    }
    let bytes = download(net, url).await?;
    let image = decode(&bytes)?;
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("tmp{}", N.fetch_add(1, Relaxed)));
    if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Some(image)
}

async fn prepare(net: &Net, request: Request, w: u32, h: u32, radius: f32) -> Option<Arc<RenderImage>> {
    let main = source(net, &request.url).await?;
    let scale = w as f32 / request.width;
    let mut out = match &request.kind {
        Kind::Cover => fill(&main, w, h),
        Kind::Backdrop(blur) => backdrop(&main, w, h, *blur, scale),
        Kind::Highlight { scene, blur } => {
            let scene = source(net, scene).await?;
            let mut out = backdrop(&main, w, h, *blur, scale);
            let width = (h * 16 / 9).max(1);
            let mut scene = fill(&scene, width, h);
            for (x, _, p) in scene.enumerate_pixels_mut() {
                p.0[3] = (p.0[3] as f32 * (x as f32 / (width as f32 * 0.45)).min(1.)) as u8;
            }
            imageops::overlay(&mut out, &scene, i64::from(w) - i64::from(width), 0);
            out
        }
        Kind::Card { covers } => {
            let mut out = backdrop(&main, w, h, Blur::CARD, scale);
            let mut fan = Vec::new();
            for url in covers {
                fan.push(source(net, url).await?);
            }
            card_fan(&mut out, &fan);
            out
        }
    };
    round(&mut out, radius);
    for p in out.pixels_mut() {
        p.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![Frame::new(out)])))
}

fn card_fan(out: &mut RgbaImage, covers: &[RgbaImage]) {
    let (w, h) = out.dimensions();
    let rem = w as f32 / 15.;
    let (cw, ch) = ((3.75 * rem).round() as u32, (3.75 / 0.7 * rem).round() as u32);
    let step = (2. * rem).round() as i64;
    let x0 = i64::from(w) - (0.5 * rem) as i64 - i64::from(cw) - step * (covers.len() as i64 - 1);
    let top = i64::from(h) + (1.25 * rem) as i64 - i64::from(ch) - rem as i64;
    let shadow = (0.5 * rem) as i64;
    for (i, cover) in covers.iter().enumerate() {
        let (x, y) = (x0 + step * i as i64, top + ((1. - 0.5 * i as f32).max(0.) * rem) as i64);
        for dx in 0..shadow {
            let shade = 1. - 0.3 * (dx as f32 / shadow as f32);
            let column = x - shadow + dx;
            for row in (y.max(0))..i64::from(h) {
                if column >= 0 && column < i64::from(w) {
                    let p = out.get_pixel_mut(column as u32, row as u32);
                    for c in &mut p.0[..3] {
                        *c = (*c as f32 * shade) as u8;
                    }
                }
            }
        }
        let mut cover = fill(cover, cw, ch);
        round(&mut cover, 0.5 * rem / 1.52);
        imageops::overlay(out, &cover, x, y);
    }
}

fn fill(source: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = source.dimensions();
    let (cw, ch) = crop_size(sw, sh, w, h);
    let cut = imageops::crop_imm(source, (sw - cw) / 2, (sh - ch) / 2, cw, ch);
    imageops::resize(&*cut, w, h, imageops::FilterType::Lanczos3)
}

fn crop_size(sw: u32, sh: u32, w: u32, h: u32) -> (u32, u32) {
    let ratio = f64::from(w) / f64::from(h);
    if f64::from(sw) / f64::from(sh) > ratio {
        ((f64::from(sh) * ratio).round().max(1.) as u32, sh)
    } else {
        (sw, (f64::from(sw) / ratio).round().max(1.) as u32)
    }
}

/// Desfoca numa miniatura de 1/8 e amplia: o mesmo resultado, muito mais barato.
fn backdrop(source: &RgbaImage, w: u32, h: u32, blur: Blur, scale: f32) -> RgbaImage {
    let (sw, sh) = ((w / 8).max(1), (h / 8).max(1));
    // o protótipo estica o fundo 40% além das bordas
    let big = fill(source, sw * 14 / 10 + 1, sh * 14 / 10 + 1);
    let small = imageops::crop_imm(&big, (big.width() - sw) / 2, (big.height() - sh) / 2, sw, sh).to_image();
    let small = imageops::fast_blur(&small, blur.radius * scale / 8.);
    let mut out = imageops::resize(&small, w, h, imageops::FilterType::CatmullRom);
    for p in out.pixels_mut() {
        let [r, g, b, _] = p.0.map(f32::from);
        let lum = 0.213 * r + 0.715 * g + 0.072 * b;
        for (c, v) in p.0.iter_mut().zip([r, g, b]) {
            *c = ((lum + blur.saturation * (v - lum)) * blur.brightness).clamp(0., 255.) as u8;
        }
        p.0[3] = 255;
    }
    out
}

/// Foto da janela (BGRA) desfocada em 1 rem, para o fundo da busca. A GPU estica o resto.
pub fn frosted(shot: &RgbaImage, rem: f32) -> Arc<RenderImage> {
    let (w, h) = ((shot.width() / 8).max(1), (shot.height() / 8).max(1));
    let small = imageops::resize(shot, w, h, imageops::FilterType::Triangle);
    Arc::new(RenderImage::new(vec![Frame::new(imageops::fast_blur(&small, rem / 8.))]))
}

fn coverage(x: u32, y: u32, w: f32, h: f32, radius: f32) -> u32 {
    let r = (radius * 1.52).min(w.min(h) / 2.);
    let k = 1.73f32.exp2();
    (0..16)
        .filter(|s| {
            let (fx, fy) = (x as f32 + (s % 4) as f32 / 4. + 0.125, y as f32 + (s / 4) as f32 / 4. + 0.125);
            let (dx, dy) = ((r - fx).max(fx - (w - r)).max(0.) / r, (r - fy).max(fy - (h - r)).max(0.) / r);
            dx.powf(k) + dy.powf(k) <= 1.
        })
        .count() as u32
}

fn round(image: &mut RgbaImage, radius: f32) {
    let (w, h) = image.dimensions();
    let reach = (radius * 1.52).ceil() as u32 + 1;
    if radius <= 0. {
        return;
    }
    for (x, y, p) in image.enumerate_pixels_mut() {
        if (x < reach || x + reach >= w) && (y < reach || y + reach >= h) {
            p.0[3] = (u32::from(p.0[3]) * coverage(x, y, w as f32, h as f32, radius) / 16) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mascara_canto_transparente_centro_opaco_e_simetrica() {
        let (w, h, r) = (120u32, 80u32, 14.);
        let c = |x, y| coverage(x, y, w as f32, h as f32, r);
        assert_eq!(c(0, 0), 0);
        assert_eq!(c(60, 40), 16);
        assert_eq!(c(60, 0), 16);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(c(x, y), c(w - 1 - x, y), "{x},{y}");
                assert_eq!(c(x, y), c(x, h - 1 - y), "{x},{y}");
            }
        }
        let mut image = RgbaImage::from_pixel(w, h, image::Rgba([9, 9, 9, 255]));
        round(&mut image, r);
        assert_eq!((image.get_pixel(0, 0).0[3], image.get_pixel(60, 40).0[3]), (0, 255));
    }

    #[test]
    fn recorte_e_largura_em_multiplos_de_16() {
        assert_eq!(crop_size(460, 650, 100, 100), (460, 460));
        assert_eq!(crop_size(1600, 900, 70, 100), (630, 900));
        assert_eq!(pixel_size(160., 226., 1.), (160, 226));
        assert_eq!(pixel_size(161., 226., 1.), (176, 247));
        assert_eq!(pixel_size(100., 100., 1.5), (160, 160));
        assert_eq!(fill(&RgbaImage::new(30, 10), 8, 8).dimensions(), (8, 8));
    }

    #[test]
    fn disco_apaga_os_mais_antigos_ate_caber() {
        let at = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        let files = vec![("novo".into(), 40, at(30)), ("velho".into(), 40, at(10)), ("medio".into(), 40, at(20))];
        assert!(disk_excess(files.clone(), 120).is_empty());
        assert_eq!(disk_excess(files.clone(), 100), [PathBuf::from("velho")]);
        assert_eq!(disk_excess(files, 50), [PathBuf::from("velho"), PathBuf::from("medio")]);
    }

    #[test]
    fn memoria_tira_a_mais_antiga_e_nunca_a_que_esta_na_tela() {
        let items = vec![("tela".to_string(), 50, 9), ("velha".into(), 50, 1), ("media".into(), 50, 5)];
        assert!(memory_excess(items.clone(), 150, 9).is_empty());
        assert_eq!(memory_excess(items.clone(), 100, 9), ["velha"]);
        assert_eq!(memory_excess(items, 10, 9), ["velha", "media"]);
    }
}
