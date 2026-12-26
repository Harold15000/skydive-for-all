//! What is visible on the screen. Port of `Screen.swift` and `Detail.swift` from OVC (MIT, commit f343f64): the image
//! scaled to 1280 on the long side, the 64×40 signature to detect changes, and the waits (`settled`, `still`) that
//! decide when to look after an input.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use base64::Engine;

use super::clock::{now_ms, sleep_ms};
use super::geometry::{Geometry, Point, Rect};
use super::screens::{Listed, Monitor, holding};

/// Long side of the image seen by the model.
pub const LONG_EDGE: u32 = 1280;
/// Long side of an `inspect` crop.
pub const DETAIL_LONG_EDGE: u32 = 1600;
pub const SCREEN_QUALITY: u8 = 70;
pub const DETAIL_QUALITY: u8 = 90;
/// What a click view covers, in model image pixels: a label on each side of the point.
pub const VIEW_WIDTH: f64 = 300.0;
pub const VIEW_HEIGHT: f64 = 84.0;
pub const VIEW_MAX_WIDTH: u32 = 480;
pub const VIEW_QUALITY: u8 = 80;

/// BGRA pixels with no gaps between rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Bgra {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Bgra {
        assert_eq!(data.len(), (width * height * 4) as usize);
        Bgra { width, height, data }
    }

    pub fn filled(width: u32, height: u32, b: u8, g: u8, r: u8) -> Bgra {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            data.extend_from_slice(&[b, g, r, 255]);
        }
        Bgra { width, height, data }
    }

    /// Copies rows with padding (`pitch` bytes per row) into a gapless image.
    pub fn from_rows(width: u32, height: u32, pitch: usize, bytes: &[u8]) -> Bgra {
        let row = width as usize * 4;
        let mut data = Vec::with_capacity(row * height as usize);
        for y in 0..height as usize {
            data.extend_from_slice(&bytes[y * pitch..y * pitch + row]);
        }
        Bgra { width, height, data }
    }

    pub fn fill_rect(&mut self, rect: Rect, b: u8, g: u8, r: u8) {
        let x0 = rect.x.max(0.0) as u32;
        let y0 = rect.y.max(0.0) as u32;
        let x1 = (rect.max_x().min(self.width as f64)) as u32;
        let y1 = (rect.max_y().min(self.height as f64)) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * self.width + x) * 4) as usize;
                self.data[i..i + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
    }

    /// A hollow red 18-pixel box centered on the point: where it was pressed.
    pub fn mark(&mut self, x: f64, y: f64) {
        let (half, line) = (9.0, 2.0);
        for edge in [
            Rect::new(x - half, y - half, 2.0 * half, line),
            Rect::new(x - half, y + half - line, 2.0 * half, line),
            Rect::new(x - half, y - half, line, 2.0 * half),
            Rect::new(x + half - line, y - half, line, 2.0 * half),
        ] {
            self.fill_rect(edge, 0, 0, 230);
        }
    }

    /// Crop in whole pixels, within the image.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Bgra {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        let w = w.min(self.width - x).max(1);
        let h = h.min(self.height - y).max(1);
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let start = ((row * self.width + x) * 4) as usize;
            data.extend_from_slice(&self.data[start..start + (w * 4) as usize]);
        }
        Bgra { width: w, height: h, data }
    }

    /// Downscales by area averaging (never upscales). Fast and dependency-free.
    pub fn scaled(&self, width: u32, height: u32) -> Bgra {
        if width >= self.width && height >= self.height {
            return self.clone();
        }
        let (sw, sh) = (self.width as usize, self.height as usize);
        let (dw, dh) = (width.max(1) as usize, height.max(1) as usize);
        let mut out = vec![0u8; dw * dh * 4];
        // Source column bounds for each destination column.
        let xs: Vec<(usize, usize)> = (0..dw)
            .map(|x| {
                let a = x * sw / dw;
                let b = ((x + 1) * sw / dw).max(a + 1).min(sw);
                (a, b)
            })
            .collect();
        let narrow = (sw / dw).max(1);
        // The rows of each destination one are added up first, whole: the processor does many bytes at once, and the columns are
        // then gone through only once.
        let shrink = |first: usize, out: &mut [u8]| {
            let mut rows = vec![0u16; sw * 4];
            let mut acc = vec![[0u32; 4]; dw];
            for (y, line) in out.chunks_exact_mut(dw * 4).enumerate() {
                let y = first + y;
                let ya = y * sh / dh;
                let yb = ((y + 1) * sh / dh).max(ya + 1).min(sh);
                acc.fill([0; 4]);
                // As many as fit in 16 bits.
                for block in self.data[ya * sw * 4..yb * sw * 4].chunks(256 * sw * 4) {
                    rows.fill(0);
                    for row in block.chunks_exact(sw * 4) {
                        rows.iter_mut().zip(row).for_each(|(sum, v)| *sum += u16::from(*v));
                    }
                    for (acc, &(a, b)) in acc.iter_mut().zip(&xs) {
                        for p in rows[a * 4..b * 4].chunks_exact(4) {
                            (0..4).for_each(|c| acc[c] += u32::from(p[c]));
                        }
                    }
                }
                // To multiply is faster than to divide, and there are only two amounts of pixels: a column more or less.
                let parts = [narrow, narrow + 1].map(|wide| (1u64 << 32) / ((yb - ya) * wide) as u64 + 1);
                for ((px, acc), &(a, b)) in line.chunks_exact_mut(4).zip(&acc).zip(&xs) {
                    let mean = |c: usize| ((u64::from(acc[c]) * parts[b - a - narrow]) >> 32) as u8;
                    px.copy_from_slice(&[mean(0), mean(1), mean(2), 255]);
                }
            }
        };
        // A big one, among several: it is done between one image of the screen and the next.
        let hands = if sw * sh >= 1 << 20 { 4 } else { 1 };
        let part = dh.div_ceil(hands);
        std::thread::scope(|scope| {
            let mut parts = out.chunks_mut(part * dw * 4).enumerate();
            let mine = parts.next();
            for (i, rows) in parts {
                let shrink = &shrink;
                scope.spawn(move || shrink(i * part, rows));
            }
            if let Some((_, rows)) = mine {
                shrink(0, rows);
            }
        });
        Bgra { width: width.max(1), height: height.max(1), data: out }
    }

    pub fn jpeg(&self, quality: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let encoder = jpeg_encoder::Encoder::new(&mut out, quality);
        if encoder
            .encode(&self.data, self.width as u16, self.height as u16, jpeg_encoder::ColorType::Bgra)
            .is_err()
        {
            return Vec::new();
        }
        out
    }
}

/// Model image size for a monitor: long side at most 1280.
pub fn model_size(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height).max(1) as f64;
    let scale = (LONG_EDGE as f64 / long).min(1.0);
    (((width as f64) * scale).round().max(1.0) as u32, ((height as f64) * scale).round().max(1.0) as u32)
}

pub const SIGNATURE_COLUMNS: usize = 64;
pub const SIGNATURE_ROWS: usize = 40;
pub const SIGNATURE_CELLS: usize = SIGNATURE_COLUMNS * SIGNATURE_ROWS;
/// A real change, not a blinking cursor: see `Frame::differs_materially`.
pub const MATERIAL_CELLS: usize = 6;

/// 64×40 brightness thumbnail, only to know if the screen changed.
pub fn signature(img: &Bgra) -> Vec<u8> {
    let (w, h) = (img.width as usize, img.height as usize);
    if w == 0 || h == 0 {
        return vec![];
    }
    let mut sums = vec![0u32; SIGNATURE_CELLS];
    let mut counts = vec![0u32; SIGNATURE_CELLS];
    for y in (0..h).step_by(3) {
        let row_cell = y * SIGNATURE_ROWS / h * SIGNATURE_COLUMNS;
        for x in (0..w).step_by(3) {
            let i = (y * w + x) * 4;
            let p = &img.data[i..i + 3];
            let cell = row_cell + x * SIGNATURE_COLUMNS / w;
            sums[cell] += (p[0] as u32 + 2 * p[1] as u32 + p[2] as u32) / 4;
            counts[cell] += 1;
        }
    }
    sums.iter().zip(counts.iter()).map(|(s, c)| (s / (*c).max(1)) as u8).collect()
}

/// The cell of the signature that this point of the image is in.
pub fn cell_of(frame: &Frame, p: Point) -> Point {
    let column = p.x * SIGNATURE_COLUMNS as f64 / f64::from(frame.width().max(1));
    let row = p.y * SIGNATURE_ROWS as f64 / f64::from(frame.height().max(1));
    Point::new(column.floor(), row.floor())
}

pub fn place_of(cell: usize) -> Point {
    Point::new((cell % SIGNATURE_COLUMNS) as f64, (cell / SIGNATURE_COLUMNS) as f64)
}

/// Whether it is in one of these places, which are in cells too.
pub fn is_in(places: &[Rect], cell: usize) -> bool {
    places.iter().any(|r| r.contains(place_of(cell)))
}

pub fn changed_cells(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b.iter()).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12).count()
}

static NEXT_FRAME: AtomicU64 = AtomicU64::new(1);

/// A captured screen. `image` is the model image (BGRA); `original` is the full-size capture for `inspect`. The JPEG
/// is made the first time it is requested.
pub struct Frame {
    pub id: u64,
    pub geometry: Geometry,
    pub captured_at: f64,
    pub signature: Vec<u8>,
    pub image: Bgra,
    pub original: Option<Arc<Bgra>>,
    pub(super) jpeg: OnceLock<Arc<Vec<u8>>>,
}

/// The same capture.
impl PartialEq for Frame {
    fn eq(&self, other: &Frame) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame#{} {}x{} @{:.0}", self.id, self.image.width, self.image.height, self.captured_at)
    }
}

impl Frame {
    /// Builds the model frame from the monitor `display` capture.
    pub fn from_capture(original: impl Into<Arc<Bgra>>, display: Rect, captured_at: f64) -> Frame {
        let original = original.into();
        let (w, h) = model_size(original.width, original.height);
        let image = original.scaled(w, h);
        let geometry = Geometry { display, width: image.width, height: image.height };
        let signature = signature(&image);
        Frame {
            id: NEXT_FRAME.fetch_add(1, Ordering::Relaxed),
            geometry,
            captured_at,
            signature,
            image,
            original: Some(original),
            jpeg: OnceLock::new(),
        }
    }

    /// A frame without an original capture (tests, synthetic image).
    pub fn from_image(image: Bgra, display: Rect, captured_at: f64) -> Frame {
        let geometry = Geometry { display, width: image.width, height: image.height };
        let signature = signature(&image);
        Frame {
            id: NEXT_FRAME.fetch_add(1, Ordering::Relaxed),
            geometry,
            captured_at,
            signature,
            image,
            original: None,
            jpeg: OnceLock::new(),
        }
    }

    pub fn width(&self) -> u32 {
        self.image.width
    }

    pub fn height(&self) -> u32 {
        self.image.height
    }

    pub fn jpeg(&self) -> Arc<Vec<u8>> {
        self.jpeg.get_or_init(|| Arc::new(self.image.jpeg(SCREEN_QUALITY))).clone()
    }

    pub fn data_url(&self) -> String {
        data_url(&self.jpeg())
    }

    pub fn changed_cells(&self, old: &Frame) -> usize {
        changed_cells(&self.signature, &old.signature)
    }

    /// Six cells are roughly a small button. A blinking cursor or the clock stays below that.
    pub fn differs_materially(&self, old: &Frame) -> bool {
        self.changed_cells(old) >= MATERIAL_CELLS
    }

    /// The cells that a window covers, and the ones around it, for its shadow.
    pub fn cells_under(&self, window: &Rect) -> Rect {
        let first = cell_of(self, self.geometry.to_image(Point::new(window.x, window.y)));
        let last = cell_of(self, self.geometry.to_image(Point::new(window.max_x(), window.max_y())));
        Rect::new(first.x - 1.0, first.y - 1.0, last.x - first.x + 3.0, last.y - first.y + 3.0)
    }

    /// The same as `differs_materially`, out of these windows: where the ones of the app are and were. They come out in the captures of
    /// some systems, and the capsule goes from a drop to a pill as large as a dialog.
    pub fn differs_out_of(&self, old: &Frame, windows: &[Rect]) -> bool {
        if !self.differs_materially(old) {
            return false;
        }
        let hidden: Vec<Rect> = windows.iter().map(|w| self.cells_under(w)).collect();
        let pairs = self.signature.iter().zip(&old.signature).enumerate();
        pairs.filter(|(c, (a, b))| changed_cells(&[**a], &[**b]) > 0 && !is_in(&hidden, *c)).count() >= MATERIAL_CELLS
    }

    /// What was around a point in the model image, with the point marked, so the reflection knows what was clicked.
    /// Comes from the original capture if available, as it reads better, and never exceeds `VIEW_MAX_WIDTH`.
    pub fn view_at(&self, x: f64, y: f64) -> Option<Bgra> {
        let (iw, ih) = (self.image.width as f64, self.image.height as f64);
        if !(x.is_finite() && y.is_finite()) || x < 0.0 || y < 0.0 || x >= iw || y >= ih {
            return None;
        }
        let source: &Bgra = self.original.as_deref().unwrap_or(&self.image);
        let k = source.width as f64 / iw;
        let w = (VIEW_WIDTH.min(iw) * k).floor();
        let h = (VIEW_HEIGHT.min(ih) * k).floor();
        let left = (x * k - w / 2.0).clamp(0.0, source.width as f64 - w).floor();
        let top = (y * k - h / 2.0).clamp(0.0, source.height as f64 - h).floor();
        let mut view = source.crop(left as u32, top as u32, w as u32, h as u32);
        let (mut px, mut py) = (x * k - left, y * k - top);
        if view.width > VIEW_MAX_WIDTH {
            let s = VIEW_MAX_WIDTH as f64 / view.width as f64;
            view = view.scaled(VIEW_MAX_WIDTH, (view.height as f64 * s).round() as u32);
            (px, py) = (px * s, py * s);
        }
        view.mark(px, py);
        Some(view)
    }

    /// A crop of the original capture to read small text. Coordinates in model image pixels.
    pub fn detail(&self, x: f64, y: f64, w: f64, h: f64) -> Result<Detail, &'static str> {
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
            return Err("empty");
        }
        let (iw, ih) = (self.image.width as f64, self.image.height as f64);
        if x >= iw || y >= ih || x + w <= 0.0 || y + h <= 0.0 {
            return Err("outside");
        }
        let original = self.original.as_ref().ok_or("unavailable")?;
        let (nw, nh) = (original.width as f64, original.height as f64);
        let (sx, sy) = (nw / iw, nh / ih);
        let snap = |from: f64, to: f64, scale: f64, limit: f64| {
            let start = (from * scale).floor().max(0.0).min(limit - 1.0);
            (start, ((to * scale).ceil().max(start + 1.0)).min(limit))
        };
        let (left, right) = snap(x, x + w, sx, nw);
        let (top, bottom) = snap(y, y + h, sy, nh);
        let cut = original.crop(left as u32, top as u32, (right - left) as u32, (bottom - top) as u32);
        let shrink = (DETAIL_LONG_EDGE as f64 / cut.width.max(cut.height) as f64).min(1.0);
        let (dw, dh) = (
            ((cut.width as f64 * shrink).round().max(1.0)) as u32,
            ((cut.height as f64 * shrink).round().max(1.0)) as u32,
        );
        let picture = if dw != cut.width || dh != cut.height { cut.scaled(dw, dh) } else { cut };
        Ok(Detail {
            jpeg: picture.jpeg(DETAIL_QUALITY),
            region: Rect::new(left / sx, top / sy, (right - left) / sx, (bottom - top) / sy),
            width: picture.width,
            height: picture.height,
        })
    }
}

pub fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg))
}

/// A screen region at full resolution, for reading.
#[derive(Clone, Debug)]
pub struct Detail {
    pub jpeg: Vec<u8>,
    /// What was actually cropped, in model image pixels.
    pub region: Rect,
    pub width: u32,
    pub height: u32,
}

impl Detail {
    pub fn data_url(&self) -> String {
        data_url(&self.jpeg)
    }
}

/// Whoever looks at each image of a monitor as soon as it comes, before it is made smaller for the model.
pub trait Eye: Send + Sync {
    /// `at`: when it was composed. It must not take long: the capture waits.
    fn see(&self, image: &Arc<Bgra>, display: Rect, at: f64);
    /// Where the app itself is moving something in the images of that monitor: that it changes says nothing of what is there.
    fn own(&self, _display: Rect, _at: f64) -> Vec<Rect> {
        Vec::new()
    }
    /// How long the next image of that monitor can wait if nobody else asks for it, in milliseconds since the last one.
    fn pause(&self, _display: Rect, _now: f64) -> f64 {
        0.0
    }
}

/// Where the frames come from.
pub trait FrameSource: Send + Sync {
    fn latest(&self) -> Option<Arc<Frame>>;
    /// How long `latest` is known to show the current screen, whether it changed or not.
    fn checked_at(&self) -> f64;
    /// Someone will need the screen soon (starts talking or typing): ensure the capture is running.
    fn wake(&self) {}
    /// The app is on hold, or goes on. On hold, what is open closes at once, and nobody opens it.
    fn hold(&self, _on: bool) {}
    /// From now on `eye` sees each image as soon as it comes. It does not open anything.
    fn follow(&self, _eye: &Arc<dyn Eye>) {}
    /// What moves on its own in the captured area, if the capture tracks it.
    fn motion(&self) -> Option<Arc<super::motion::Motion>> {
        None
    }
    /// All the monitors, in the order they are numbered, when there are several. None with only one: this is its capture.
    fn screens(&self) -> Vec<Screen> {
        Vec::new()
    }
    /// `Monitor::id` of the one the user is on: where the pointer is or, if the system does not say, the keyboard.
    fn user_on(&self) -> Option<String> {
        None
    }
    /// The monitors there are, also when there is only one, to show them to the user. It opens no capture.
    fn listed(&self) -> Vec<Listed> {
        Vec::new()
    }
}

/// One of several monitors.
#[derive(Clone)]
pub struct Screen {
    pub monitor: Monitor,
    /// Its capture. None if the user does not let the app see it (`screens`).
    pub frames: Option<Arc<dyn FrameSource>>,
}

/// The capture of the monitor at `display`, among several: None if it is gone. With only one, `frames` itself.
pub fn capture_of(frames: &Arc<dyn FrameSource>, display: Rect) -> Option<Arc<dyn FrameSource>> {
    let screens = frames.screens();
    if screens.is_empty() {
        return Some(frames.clone());
    }
    screens.into_iter().find(|s| s.monitor.rect == display)?.frames
}

/// The monitor at `display`, also when there is only one. None if it is gone.
pub fn monitor_of(frames: &Arc<dyn FrameSource>, display: Rect) -> Option<Monitor> {
    let mut all: Vec<Monitor> = frames.screens().into_iter().map(|s| s.monitor).collect();
    if all.is_empty() {
        all = frames.listed().into_iter().map(|one| one.monitor).collect();
    }
    all.into_iter().find(|m| m.rect == display)
}

/// The capture of the monitor that has most of `area`, among several: None if the app may not see that one. With only one,
/// `frames` itself.
pub fn capture_at(frames: &Arc<dyn FrameSource>, area: Rect) -> Option<Arc<dyn FrameSource>> {
    let mut screens = frames.screens();
    if screens.is_empty() {
        return Some(frames.clone());
    }
    let rects: Vec<Rect> = screens.iter().map(|s| s.monitor.rect).collect();
    screens.swap_remove(holding(&rects, &area)?).frames
}

/// The newest frame once the screen is known up to `time`. A click whose result is already visible does not wait.
/// `stop` ends the wait (returns None).
pub fn settled(
    frames: &dyn FrameSource,
    time: f64,
    click: Option<&ClickResult>,
    timeout: f64,
    stop: &dyn Fn() -> bool,
) -> Option<Arc<Frame>> {
    let mut result: Option<Arc<Frame>> = None;
    // The last image that was judged. To judge it again would be to ask again where the windows of the app are.
    let mut judged = None;
    while frames.checked_at() < time && now_ms() < time + timeout {
        let checked = frames.checked_at();
        if let (Some(click), Some(now)) = (click, frames.latest()) {
            if let Some(r) = &result {
                if checked > r.captured_at && !now.differs_materially(r) {
                    return Some(now);
                }
            }
            if judged != Some(now.id) && result.as_ref().is_none_or(|r| now.differs_materially(r)) {
                judged = Some(now.id);
                result = if click.shows_in(&now) { Some(now) } else { None };
            }
        }
        if stop() {
            return None;
        }
        sleep_ms(5.0);
    }
    frames.latest()
}

/// The newest frame when nothing has moved for `quiet` ms, up to `timeout`.
pub fn still(frames: &dyn FrameSource, quiet: f64, timeout: f64, stop: &dyn Fn() -> bool) -> Option<Arc<Frame>> {
    let start = now_ms();
    let mut seen = frames.latest();
    let mut since = start;
    while frames.checked_at() < since + quiet && now_ms() < start + timeout {
        if stop() {
            return None;
        }
        sleep_ms(5.0);
        if let Some(now) = frames.latest() {
            let moved = match &seen {
                Some(s) => now.id != s.id && now.differs_materially(s),
                None => true,
            };
            if moved {
                seen = Some(now);
                since = now_ms();
            }
        }
    }
    frames.latest()
}

pub const PATCH_W: f64 = 72.0;
pub const PATCH_H: f64 = 32.0;
pub const MAX_CHANGED_FRACTION: f64 = 0.08;
pub const CHANNEL_THRESHOLD: i32 = 22;

/// Fraction of pixels in the 72×32 patch around `pixel` where any channel changed by more than 22.
pub fn changed_fraction(old: &Frame, new: &Frame, pixel: Point) -> Option<f64> {
    let (w, h) = (old.image.width as i64, old.image.height as i64);
    if w != new.image.width as i64 || h != new.image.height as i64 || w == 0 || h == 0 {
        return None;
    }
    if old.id == new.id {
        return Some(0.0);
    }
    let x0 = ((pixel.x - PATCH_W / 2.0).floor() as i64).max(0);
    let y0 = ((pixel.y - PATCH_H / 2.0).floor() as i64).max(0);
    let x1 = ((pixel.x + PATCH_W / 2.0).ceil() as i64).min(w);
    let y1 = ((pixel.y + PATCH_H / 2.0).ceil() as i64).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (a, b) = (&old.image.data, &new.image.data);
    let mut changed = 0u64;
    for y in y0..y1 {
        let mut i = ((y * w + x0) * 4) as usize;
        for _ in x0..x1 {
            if (a[i] as i32 - b[i] as i32).abs() > CHANNEL_THRESHOLD
                || (a[i + 1] as i32 - b[i + 1] as i32).abs() > CHANNEL_THRESHOLD
                || (a[i + 2] as i32 - b[i + 2] as i32).abs() > CHANNEL_THRESHOLD
            {
                changed += 1;
            }
            i += 4;
        }
    }
    Some(changed as f64 / ((x1 - x0) * (y1 - y0)) as f64)
}

/// What distinguishes a click that already did something from one that has not: a post-click image where the click
/// site changed and something far from it also changed.
#[derive(Clone)]
pub struct ClickResult {
    pub before: Arc<Frame>,
    pub pixel: Point,
    pub at: f64,
    /// Where the windows of the app are and were, if the captures have them. What it says of itself is no result.
    pub own: Arc<dyn Fn() -> Vec<Rect> + Send + Sync>,
}

impl ClickResult {
    pub fn shows_in(&self, now: &Frame) -> bool {
        if now.id == self.before.id || now.captured_at <= self.at || now.geometry != self.before.geometry {
            return false;
        }
        let Some(spot) = changed_fraction(&self.before, now, self.pixel) else { return false };
        if spot <= MAX_CHANGED_FRACTION
            || now.signature.len() != SIGNATURE_CELLS
            || self.before.signature.len() != now.signature.len()
        {
            return false;
        }
        let column = (self.pixel.x as i64) * SIGNATURE_COLUMNS as i64 / (now.width().max(1) as i64);
        let row = (self.pixel.y as i64) * SIGNATURE_ROWS as i64 / (now.height().max(1) as i64);
        let mut away: Vec<usize> = (0..SIGNATURE_CELLS)
            .filter(|i| {
                let c = (*i % SIGNATURE_COLUMNS) as i64;
                let r = (*i / SIGNATURE_COLUMNS) as i64;
                (c - column).abs() > 3 || (r - row).abs() > 1
            })
            .filter(|i| (now.signature[*i] as i32 - self.before.signature[*i] as i32).abs() > 12)
            .collect();
        if away.len() >= MATERIAL_CELLS {
            let own: Vec<Rect> = (self.own)().iter().map(|w| now.cells_under(w)).collect();
            away.retain(|cell| !is_in(&own, *cell));
        }
        away.len() >= MATERIAL_CELLS
    }
}

/// When the next look must happen after the commands of a turn.
#[derive(Clone, Default)]
pub struct Pacing {
    pub input: Option<f64>,
    pub wait: Option<f64>,
    /// Only when everything the turn did was a left click.
    pub click: Option<ClickResult>,
}

impl Pacing {
    pub fn look_at(&self, settle: f64, interval: f64) -> Option<f64> {
        [self.input.map(|t| t + settle), self.wait.map(|t| t - interval)]
            .into_iter()
            .flatten()
            .reduce(f64::max)
    }
}

/// When a written task can be looked at for the first time: after the keyboard returns to the user's app.
pub struct FocusReturn {
    pub deadline: f64,
    returned_at: Option<f64>,
}

pub enum FocusVerdict {
    Wait,
    Confirmed,
    TimedOut,
}

impl FocusReturn {
    pub const SETTLE: f64 = 40.0;
    pub const LIMIT: f64 = 200.0;

    pub fn new(sent_at: f64) -> FocusReturn {
        FocusReturn { deadline: sent_at + Self::LIMIT, returned_at: None }
    }

    /// `held`: the app still has the keyboard. `checked_at`: until when the newest image is current.
    pub fn check(&mut self, now: f64, held: bool, checked_at: f64) -> FocusVerdict {
        self.returned_at = if held { None } else { self.returned_at.or(Some(now)) };
        if let Some(r) = self.returned_at {
            if checked_at >= r + Self::SETTLE {
                return FocusVerdict::Confirmed;
            }
        }
        if now < self.deadline { FocusVerdict::Wait } else { FocusVerdict::TimedOut }
    }
}

/// The only image sent before the user asks for anything (the warm-up): shapes, never their screen.
pub fn synthetic_frame() -> Frame {
    synthetic_frame_of(1280, 800)
}

/// The same invented screen, of `width` × `height`: light background, a button in the middle and a bar at the bottom.
pub fn synthetic_frame_of(width: u32, height: u32) -> Frame {
    let (w, h) = (f64::from(width), f64::from(height));
    let mut img = Bgra::filled(width, height, 237, 237, 237);
    img.fill_rect(Rect::new(w * 0.40625, h * 0.45, w * 0.1875, h * 0.1), 230, 102, 51);
    img.fill_rect(Rect::new(0.0, h * 0.965, w, h * 0.035), 191, 191, 191);
    Frame::from_image(img, Rect::new(0.0, 0.0, w, h), now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_signs() {
        let mut img = Bgra::filled(2560, 1440, 10, 10, 10);
        img.fill_rect(Rect::new(0.0, 0.0, 1280.0, 1440.0), 250, 250, 250);
        let f = Frame::from_capture(img, Rect::new(0.0, 0.0, 2560.0, 1440.0), now_ms());
        assert_eq!((f.width(), f.height()), (1280, 720));
        assert_eq!(f.signature.len(), SIGNATURE_CELLS);
        assert!(f.signature[0] > 200 && f.signature[SIGNATURE_COLUMNS - 1] < 20);
        let jpeg = f.jpeg();
        assert!(jpeg.len() > 100 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);
        let d = f.detail(600.0, 300.0, 100.0, 50.0).unwrap();
        assert_eq!((d.width, d.height), (200, 100));
        assert_eq!(d.region, Rect::new(600.0, 300.0, 100.0, 50.0));
    }

    #[test]
    fn each_pixel_of_a_smaller_image_is_the_mean_of_the_ones_it_covers() {
        for (sw, sh, dw, dh) in [(1920, 1080, 1280, 720), (2560, 1600, 1280, 800), (701, 333, 480, 100), (90, 40, 70, 60), (40, 900, 3, 2)] {
            let data = (0..sw * sh * 4u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 23) as u8).collect();
            let image = Bgra::new(sw, sh, data);
            let small = image.scaled(dw, dh);
            assert_eq!((small.width, small.height, small.data.len()), (dw, dh, (dw * dh * 4) as usize));
            let covered = |at: u32, from: u32, to: u32| at * from / to..((at + 1) * from / to).max(at * from / to + 1);
            for (x, y) in (0..dh).step_by(7).flat_map(|y| (0..dw).step_by(5).map(move |x| (x, y))).chain([(dw - 1, dh - 1)]) {
                let (xs, ys) = (covered(x, sw, dw), covered(y, sh, dh));
                let mean = |c: u32| {
                    let sum: u32 = ys.clone().flat_map(|y| xs.clone().map(move |x| (y * sw + x) * 4 + c)).map(|i| u32::from(image.data[i as usize])).sum();
                    (sum / (xs.len() * ys.len()) as u32) as u8
                };
                let i = ((y * dw + x) * 4) as usize;
                assert_eq!(small.data[i..i + 4], [mean(0), mean(1), mean(2), 255], "{sw}x{sh} to {dw}x{dh}, {x},{y}");
            }
        }
    }

    #[test]
    fn a_click_view_is_a_small_marked_crop_of_the_capture() {
        let red = |v: &Bgra, x: u32, y: u32| v.data[((y * v.width + x) * 4) as usize..][..3] == [0, 0, 230];
        // Capture at double the model image size: the crop comes from the capture, but does not exceed 480 in width.
        let f = Frame::from_capture(Bgra::filled(2560, 1440, 200, 200, 200), Rect::new(0.0, 0.0, 2560.0, 1440.0), now_ms());
        let v = f.view_at(640.0, 360.0).unwrap();
        assert_eq!((v.width, v.height), (480, 134));
        // The red box surrounds the point, which stays in the center and is not covered.
        assert!(red(&v, 240 - 9, 67) && red(&v, 240 + 8, 67) && red(&v, 240, 67 - 9));
        assert!(!red(&v, 240, 67));
        // At an edge the crop does not leave the image, and the mark stays at its point.
        let small = Frame::from_image(Bgra::filled(1280, 720, 200, 200, 200), Rect::new(0.0, 0.0, 1280.0, 720.0), now_ms());
        let v = small.view_at(1270.0, 5.0).unwrap();
        assert_eq!((v.width, v.height), (300, 84));
        assert!(red(&v, 290 - 9, 5));
        assert!(small.view_at(1280.0, 5.0).is_none());
        assert!(small.view_at(f64::NAN, 5.0).is_none());
        assert!(v.jpeg(VIEW_QUALITY).len() > 100);
    }

    #[test]
    fn patch_and_click_result() {
        let display = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let base = Bgra::filled(1280, 800, 0, 0, 0);
        let a = Arc::new(Frame::from_image(base.clone(), display, 1.0));
        let mut changed = base.clone();
        // A button that lights up under the click: inside the 72×32 patch and the nearby cells.
        changed.fill_rect(Rect::new(612.0, 386.0, 56.0, 28.0), 255, 255, 255);
        let b = Frame::from_image(changed.clone(), display, 10.0);
        let f = changed_fraction(&a, &b, Point::new(640.0, 400.0)).unwrap();
        assert!(f > MAX_CHANGED_FRACTION);
        assert_eq!(changed_fraction(&a, &b, Point::new(100.0, 100.0)).unwrap(), 0.0);
        // Only the click site changed: no result yet.
        let own: Arc<std::sync::Mutex<Vec<Rect>>> = Arc::default();
        let windows = own.clone();
        let own_now = Arc::new(move || windows.lock().unwrap().clone());
        let click = ClickResult { before: a.clone(), pixel: Point::new(640.0, 400.0), at: 5.0, own: own_now };
        assert!(!click.shows_in(&b));
        // And something far away (a menu opening): yes. Not if it is the app itself, which says what it is doing.
        let far = Rect::new(0.0, 0.0, 300.0, 200.0);
        changed.fill_rect(far, 255, 255, 255);
        let c = Frame::from_image(changed, display, 10.0);
        assert!(click.shows_in(&c));
        own.lock().unwrap().push(far);
        assert!(!click.shows_in(&c));
    }

    /// While there was no result, the same image was judged again every 5 ms, and the desktop was asked for all its windows each time.
    #[test]
    fn an_image_is_judged_once_for_the_result_of_a_click() {
        struct Behind(Arc<Frame>);
        impl FrameSource for Behind {
            fn latest(&self) -> Option<Arc<Frame>> {
                Some(self.0.clone())
            }
            fn checked_at(&self) -> f64 {
                0.0
            }
        }
        let (display, far) = (Rect::new(0.0, 0.0, 1280.0, 800.0), Rect::new(0.0, 0.0, 300.0, 200.0));
        let before = Arc::new(Frame::from_image(Bgra::filled(1280, 800, 0, 0, 0), display, 1.0));
        let mut image = before.image.clone();
        [Rect::new(612.0, 386.0, 56.0, 28.0), far].into_iter().for_each(|lit| image.fill_rect(lit, 255, 255, 255));
        let now = Behind(Arc::new(Frame::from_image(image, display, 10.0)));
        let asked = Arc::new(std::sync::Mutex::new(0));
        let count = asked.clone();
        let own = Arc::new(move || {
            *count.lock().unwrap() += 1;
            vec![far]
        });
        let click = ClickResult { before, pixel: Point::new(640.0, 400.0), at: 5.0, own };
        settled(&now, now_ms(), Some(&click), 100.0, &|| false);
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[test]
    fn pacing() {
        let p = Pacing { input: Some(100.0), wait: Some(150.0), click: None };
        assert_eq!(p.look_at(120.0, 100.0), Some(220.0));
        assert_eq!(Pacing::default().look_at(120.0, 100.0), None);
    }
}
