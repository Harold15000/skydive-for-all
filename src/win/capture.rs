//! The screen: Windows.Graphics.Capture of each monitor. Based on `win/capture.rs` from the Freefall client for Windows
//! (MIT): own D3D11 device, a thread-free frame pool and copy to the CPU.
//!
//! Windows only sends a frame when something changes. Each one carries the time it was composed; if none is new when
//! checked, the screen is considered known until shortly before that check (the time it takes for a change to be
//! composed and arrive). The capture of a monitor opens when requested (`wake`, or the brain looking) and closes itself
//! 15 s after the last use; while open, Windows shows its yellow border.
//!
//! Something also changes for Windows when it is a window that is left out of the images, as each time that a mark moves: another
//! frame, all the same. The graphics card says it, with a small copy of each one (`glance`).

use std::cell::OnceCell;
use std::sync::Arc;

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FORMAT_SUPPORT_MIP_AUTOGEN, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::Interface;

use super::ensure_com;
use super::monitors::{self, Monitors};
use crate::core::capture::{Capture, Shared, Trouble};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::glance::{Arrived, Glance, copy_rows, halvings, renew_rows};
use crate::core::screen::{Bgra, FrameSource};
use crate::core::screens::Monitor;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// How often to check for a new frame.
const POLL_MS: f64 = 8.0;
/// How long it takes for a change in an app to arrive as a frame: until the next composition (16.7 ms at 60 Hz) and
/// delivery. Without a new frame, the screen is known until the last check minus this.
const LAG_MS: f64 = 22.0;
/// The capture closes this long after the last time someone requested it.
const IDLE_CLOSE_MS: f64 = 15_000.0;
/// How often to verify that the monitor is still the same.
const LAYOUT_CHECK_MS: f64 = 1_000.0;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("capture: {what}: {e}")
}

struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

impl D3d {
    fn new(driver: D3D_DRIVER_TYPE) -> Result<D3d, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: valid output pointers during the call.
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(err("D3D11 device"))?;
        let device = device.ok_or("capture: no D3D11 device")?;
        let context = context.ok_or("capture: no D3D11 context")?;
        // Windows uses the device from its capture thread while this copies and reads in the immediate context.
        let guard: ID3D11Multithread = context.cast().map_err(err("D3D11 multithreading"))?;
        // SAFETY: a valid context; only sets a flag.
        let _ = unsafe { guard.SetMultithreadProtected(true) };
        let dxgi: IDXGIDevice = device.cast().map_err(err("DXGI device"))?;
        // SAFETY: a valid DXGI device.
        let winrt: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.and_then(|i| i.cast()).map_err(err("WinRT device"))?;
        Ok(D3d { device, context, winrt })
    }

    fn texture(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, String> {
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: valid pointers during the call.
        unsafe { self.device.CreateTexture2D(desc, None, Some(&mut texture)) }.map_err(err("texture"))?;
        texture.ok_or_else(|| "capture: no texture".into())
    }

    /// One that the processor can read, for copies of the ones like `desc`.
    fn staging(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, String> {
        self.texture(&D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..*desc
        })
    }

    /// What is in the first rows of a texture made with `staging`: `take` gets the bytes from each one to the next, and all of them.
    fn read<R>(&self, staging: &ID3D11Texture2D, (w, h): (u32, u32), take: impl FnOnce(usize, &[u8]) -> R) -> Result<R, String> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: it is mapped and unmapped on this thread, and only read while mapped.
        unsafe {
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(err("map"))?;
            let (pitch, row) = (mapped.RowPitch as usize, w as usize * 4);
            // D3D11 guarantees `pitch` bytes per row except for the last one, which may end right after its pixels.
            let taken = if mapped.pData.is_null() || h == 0 || row == 0 || pitch < row {
                Err("capture: short read".to_string())
            } else {
                Ok(take(pitch, std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h as usize - 1) + row)))
            };
            self.context.Unmap(staging, 0);
            taken
        }
    }
}

/// The last image in the card and, under it, the same one each time half as big, up to its small copy.
struct Levels {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    /// Which one is the small copy, its size, and where it is read.
    level: u32,
    size: (u32, u32),
    small: ID3D11Texture2D,
}

impl Levels {
    /// None: this card cannot make them of the ones like `desc`, or they are small as they are.
    fn of(d3d: &D3d, desc: &D3D11_TEXTURE2D_DESC) -> Option<Levels> {
        let level = halvings(desc.Width, desc.Height);
        // SAFETY: a question to our device.
        let can = unsafe { d3d.device.CheckFormatSupport(desc.Format) }.ok()?;
        if level == 0 || can & D3D11_FORMAT_SUPPORT_MIP_AUTOGEN.0 as u32 == 0 {
            return None;
        }
        let texture = d3d.texture(&D3D11_TEXTURE2D_DESC {
            MipLevels: level + 1,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            ..*desc
        });
        let texture = texture.ok()?;
        let mut view: Option<ID3D11ShaderResourceView> = None;
        // SAFETY: a texture of our device; without a description, the view is of all its levels.
        unsafe { d3d.device.CreateShaderResourceView(&texture, None, Some(&mut view)) }.ok()?;
        let size = ((desc.Width >> level).max(1), (desc.Height >> level).max(1));
        let small = d3d.staging(&D3D11_TEXTURE2D_DESC { Width: size.0, Height: size.1, ..*desc }).ok()?;
        Some(Levels { texture, view: view?, level, size, small })
    }
}

/// What the frames of a size go through to be read.
struct Copies {
    desc: D3D11_TEXTURE2D_DESC,
    whole: ID3D11Texture2D,
    /// Made when they are needed: the first frame does without them. None: this card cannot.
    levels: OnceCell<Option<Levels>>,
    /// How many whole ones have been read.
    #[cfg(test)]
    reads: usize,
}

impl Copies {
    fn of(d3d: &D3d, desc: &D3D11_TEXTURE2D_DESC) -> Result<Copies, String> {
        Ok(Copies {
            desc: *desc,
            whole: d3d.staging(desc)?,
            levels: OnceCell::new(),
            #[cfg(test)]
            reads: 0,
        })
    }
}

/// An image in the card: `texture` or, without it, the last one that there was, which is still in the levels.
struct InCard<'a> {
    d3d: &'a D3d,
    copies: &'a mut Copies,
    texture: Option<&'a ID3D11Texture2D>,
    /// What the monitor takes up of it.
    size: (u32, u32),
}

impl Arrived for InCard<'_> {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn small(&mut self, last: &mut Vec<u8>) -> Option<bool> {
        let (d3d, desc, texture) = (self.d3d, &self.copies.desc, self.texture?);
        let levels = self.copies.levels.get_or_init(|| Levels::of(d3d, desc)).as_ref()?;
        // SAFETY: textures of our device. The first level is of the size and the format of `texture`, and `small`, of its own.
        unsafe {
            let context = &d3d.context;
            context.CopySubresourceRegion(&levels.texture, 0, 0, 0, 0, texture, 0, None);
            context.GenerateMips(&levels.view);
            context.CopySubresourceRegion(&levels.small, 0, 0, 0, 0, &levels.texture, levels.level, None);
        }
        let (row, rows) = (levels.size.0 as usize * 4, levels.size.1 as usize);
        let is_new = d3d.read(&levels.small, levels.size, |pitch, bytes| renew_rows(last, row, pitch, bytes, rows));
        if is_new.is_err() {
            self.copies.levels = OnceCell::from(None);
        }
        is_new.ok()
    }

    fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String> {
        #[cfg(test)]
        (self.copies.reads += 1);
        let (context, whole) = (&self.d3d.context, &self.copies.whole);
        // SAFETY: textures of our device, all of the same size and format.
        match (self.texture, self.copies.levels.get().and_then(Option::as_ref)) {
            (Some(texture), _) => unsafe { context.CopySubresourceRegion(whole, 0, 0, 0, 0, texture, 0, None) },
            (None, Some(levels)) => unsafe { context.CopySubresourceRegion(whole, 0, 0, 0, 0, &levels.texture, 0, None) },
            (None, None) => return Err("capture: no image".into()),
        }
        let (w, h) = self.size;
        let copy = |pitch: usize, bytes: &[u8]| copy_rows(memory, w as usize * 4, pitch, bytes, h as usize);
        Ok(Bgra::new(w, h, self.d3d.read(whole, self.size, copy)?))
    }
}

/// Reads the images of a capture, the ones that bring something.
#[derive(Default)]
struct Reader {
    copies: Option<Copies>,
    /// What the monitor takes up of the last one.
    size: (u32, u32),
    glance: Glance,
}

impl Reader {
    /// The image that has come, if it is not like the last one.
    fn look(&mut self, d3d: &D3d, texture: &ID3D11Texture2D, content: SizeInt32, now: f64) -> Result<Option<Arc<Bgra>>, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a texture of our device.
        unsafe { texture.GetDesc(&mut desc) };
        let size = (desc.Width, desc.Height);
        let copies = match self.copies.take().filter(|c| (c.desc.Width, c.desc.Height) == size) {
            Some(copies) => copies,
            None => Copies::of(d3d, &desc)?,
        };
        self.size = ((content.Width.max(1) as u32).min(size.0), (content.Height.max(1) as u32).min(size.1));
        let image = &mut InCard { d3d, copies: self.copies.insert(copies), texture: Some(texture), size: self.size };
        self.glance.look(image, now)
    }

    /// The last one, if nothing else has come since and it did bring something after all.
    fn settle(&mut self, d3d: &D3d, now: f64) -> Result<Option<Arc<Bgra>>, String> {
        let Some(copies) = &mut self.copies else { return Ok(None) };
        self.glance.settle(&mut InCard { d3d, copies, texture: None, size: self.size }, now)
    }
}

/// Performance clock in 100 ns units, the one from `SystemRelativeTime`.
fn qpc_100ns() -> Option<i64> {
    let (mut count, mut freq) = (0i64, 0i64);
    // SAFETY: valid output pointers.
    unsafe {
        QueryPerformanceCounter(&mut count).ok()?;
        QueryPerformanceFrequency(&mut freq).ok()?;
    }
    (freq > 0).then(|| (count as i128 * 10_000_000 / freq as i128) as i64)
}

/// An open capture of a monitor.
struct Stream {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    monitor: HMONITOR,
    reader: Reader,
    /// When its last frame was composed. None: it has not sent any yet, and the previous image says nothing about the current
    /// screen.
    composed: Option<f64>,
}

impl Stream {
    fn open(d3d: &D3d, monitor: HMONITOR) -> Result<Stream, String> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(err("interop"))?;
        // SAFETY: a monitor from EnumDisplayMonitors.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor) }.map_err(err("monitor item"))?;
        let size = item.Size().map_err(err("size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMAT, 2, size).map_err(err("frame pool"))?;
        let session = pool.CreateCaptureSession(&item).map_err(err("session"))?;
        // The pointer is not in the image: the model sees the screen, not where the app left the mouse.
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture().map_err(err("start"))?;
        Ok(Stream { pool, session, size, monitor, reader: Reader::default(), composed: None })
    }

    /// The newest frame Windows left, read. None if there is no new one, or if it is like the last one.
    fn next(&mut self, d3d: &D3d) -> Result<Option<Arc<Bgra>>, String> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(f) = newest else {
            // After the graphics driver starts again, no more come: that is not a screen where nothing changes.
            // SAFETY: a read on our own device.
            unsafe { d3d.device.GetDeviceRemovedReason() }.map_err(err("the device was lost"))?;
            return self.reader.settle(d3d, now_ms());
        };
        let content = f.ContentSize().map_err(err("content size"))?;
        if content.Width <= 0 || content.Height <= 0 {
            let _ = f.Close();
            return Ok(None);
        }
        let composed = match (f.SystemRelativeTime(), qpc_100ns()) {
            (Ok(t), Some(now)) => now_ms() - (now - t.Duration).max(0) as f64 / 10_000.0,
            _ => now_ms() - LAG_MS,
        };
        let surface = f.Surface().map_err(err("surface"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(err("surface access"))?;
        // SAFETY: the surface wraps a D3D11 texture from our device.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(err("texture"))?;
        let img = self.reader.look(d3d, &texture, content, now_ms());
        let _ = f.Close();
        if content.Width != self.size.Width || content.Height != self.size.Height {
            // The monitor changed size: new buffers for what comes next.
            self.pool.Recreate(&d3d.winrt, FORMAT, 2, content).map_err(err("recreate"))?;
            self.size = content;
        }
        let img = img?;
        self.composed = Some(composed);
        Ok(img)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// The monitors of Windows, each with its capture. The user is on the one with the pointer.
struct Desk {
    monitors: Arc<Monitors>,
    error: Trouble,
}

impl Displays for Desk {
    fn monitors(&self) -> Vec<Monitor> {
        self.monitors.now().into_iter().map(|(_, monitor)| monitor).collect()
    }

    fn user_on(&self) -> Option<String> {
        let here = monitors::under_pointer();
        self.monitors.now().into_iter().find(|(handle, _)| *handle == here).map(|(_, monitor)| monitor.id)
    }

    fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
        let monitors = self.monitors.clone();
        Arc::new(Capture::start(monitor.clone(), self.error.clone(), IDLE_CLOSE_MS, move |shared| run(shared, &monitors)))
    }

    fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub type WinFrames = Captures;

impl Captures {
    /// The monitors, with their captures closed until someone requests them. Fails if Windows cannot capture here (for
    /// example, in SSH session 0).
    pub fn start() -> Result<Arc<Captures>, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("Windows.Graphics.Capture is not available in this session".into());
        }
        let desk = Desk { monitors: Arc::default(), error: Trouble::default() };
        if desk.monitors().is_empty() {
            return Err("capture: no monitor".into());
        }
        Ok(Arc::new(Captures::new(Box::new(desk))))
    }
}

/// The rectangle of the monitor where the pointer is, in pixels of the desktop.
pub fn pointer_display() -> Option<Rect> {
    monitors::bounds(monitors::under_pointer())
}

fn run(shared: &Shared, monitors: &Monitors) {
    ensure_com();
    let device = || D3d::new(D3D_DRIVER_TYPE_HARDWARE).inspect_err(|e| shared.set_error(Some(e.clone())));
    let mut d3d = device();
    // While no one is using it, it is closed (and the yellow border goes away).
    while shared.rest() {
        let mut stream: Option<Stream> = None;
        let mut layout_checked = 0.0;
        while shared.is_wanted() {
            // The graphics driver can fail for a moment, or start again: the device from before is lost.
            let Ok(ready) = &d3d else {
                d3d = device();
                if d3d.is_err() {
                    sleep_ms(500.0);
                }
                continue;
            };
            let now = now_ms();
            if stream.is_none() || now - layout_checked > LAYOUT_CHECK_MS {
                layout_checked = now;
                // Whenever a monitor comes or goes, Windows can call the other ones something else.
                let handle = monitors.handle(&shared.monitor);
                if stream.as_ref().is_none_or(|s| Some(s.monitor) != handle) {
                    stream = None;
                    match handle.ok_or_else(|| "capture: the monitor is gone".to_string()).and_then(|h| Stream::open(ready, h)) {
                        Ok(s) => {
                            shared.set_error(None);
                            shared.motion.awake(now_ms());
                            stream = Some(s);
                        }
                        Err(e) => {
                            shared.set_error(Some(e));
                            sleep_ms(500.0);
                            d3d = device();
                            continue;
                        }
                    }
                }
            }
            let Some(s) = stream.as_mut() else { continue };
            let looked = now_ms();
            match s.next(ready) {
                Ok(image) => {
                    // Without any image yet, that nothing changes says nothing.
                    if let Some(composed) = s.composed {
                        let checked = composed.max(looked - LAG_MS);
                        match image {
                            Some(image) => shared.show(image, composed, checked),
                            None => shared.checked(checked),
                        }
                    }
                }
                Err(e) => {
                    shared.set_error(Some(e));
                    stream = None;
                    sleep_ms(200.0);
                    d3d = device();
                    continue;
                }
            }
            let spent = now_ms() - looked;
            if spent < POLL_MS {
                sleep_ms(POLL_MS - spent);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::D3D11_SUBRESOURCE_DATA;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    use super::*;
    use crate::core::motion::Motion;
    use crate::core::screen::Frame;

    /// The graphics card of this computer, and the one that Windows makes with the processor. The ones that there are.
    fn cards() -> Vec<(&'static str, D3d)> {
        let card = |name, driver| D3d::new(driver).inspect_err(|e| eprintln!("{name}: {e}")).ok().map(|d3d| (name, d3d));
        [card("hardware", D3D_DRIVER_TYPE_HARDWARE), card("WARP", D3D_DRIVER_TYPE_WARP)].into_iter().flatten().collect()
    }

    /// An image as Windows leaves it in the card.
    fn in_card(d3d: &D3d, image: &Bgra) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: image.width,
            Height: image.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: image.data.as_ptr().cast(), SysMemPitch: image.width * 4, SysMemSlicePitch: 0 };
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: the image has as many bytes as the description says.
        unsafe { d3d.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.expect("a texture");
        texture.expect("a texture")
    }

    /// Lines of something like text, `by` pixels further up.
    fn page(w: u32, h: u32, by: u32) -> Bgra {
        let mut image = Bgra::filled(w, h, 250, 250, 250);
        for i in 0..h / 16 {
            let (x, y) = (f64::from(i * 37 % 200), f64::from((i * 24 + h - by) % h));
            image.fill_rect(Rect::new(40.0 + x, y, f64::from(w) * 0.7, 11.0), 40, 60, (i * 13) as u8);
        }
        image
    }

    fn all_of(image: &Bgra) -> SizeInt32 {
        SizeInt32 { Width: image.width as i32, Height: image.height as i32 }
    }

    #[test]
    fn only_the_frames_that_bring_something_are_read() {
        for (name, d3d) in cards() {
            let mut reader = Reader::default();
            let page = page(1920, 1080, 0);
            let mut look = |image: &Bgra, now: f64| {
                let seen = reader.look(&d3d, &in_card(&d3d, image), all_of(image), now).expect(name);
                (seen, reader.copies.as_ref().map_or(0, |c| c.reads))
            };
            let (seen, reads) = look(&page, 0.0);
            assert!(seen.as_deref() == Some(&page) && reads == 1, "{name}: the first one, as it is");
            let (seen, reads) = look(&page, 1.0);
            assert!(seen.is_none() && reads == 2, "{name}: the second one is to know its small copy");
            for i in 1..=40 {
                let (seen, reads) = look(&page, 20.0 * f64::from(i));
                assert!(seen.is_none() && reads == 2, "{name}: one like the last one");
            }
            let changes = [
                ("a text cursor", Rect::new(1703.0, 500.0, 2.0, 24.0), 0),
                ("a dot", Rect::new(1801.0, 1031.0, 2.0, 2.0), 40),
                ("a grey line", Rect::new(1700.0, 1041.0, 60.0, 1.0), 225),
            ];
            for (i, (what, at, grey)) in changes.into_iter().enumerate() {
                let mut image = page.clone();
                image.fill_rect(at, grey, grey, grey);
                let (seen, reads) = look(&image, 900.0 + i as f64);
                assert!(seen.as_deref() == Some(&image) && reads == i + 3, "{name}: {what}");
            }
        }
    }

    #[test]
    fn what_the_small_copy_does_not_have_is_found_in_the_last_frame() {
        for (name, d3d) in cards() {
            let mut reader = Reader::default();
            let mut image = page(1920, 1080, 0);
            for is_first in [true, false] {
                assert_eq!(reader.look(&d3d, &in_card(&d3d, &image), all_of(&image), 0.0).expect(name).is_some(), is_first, "{name}");
            }
            image.fill_rect(Rect::new(1801.0, 1031.0, 1.0, 1.0), 249, 250, 250);
            assert!(reader.look(&d3d, &in_card(&d3d, &image), all_of(&image), 16.0).expect(name).is_none(), "{name}");
            // Its texture is no longer there, and no other one comes.
            assert!(reader.settle(&d3d, 500.0).expect(name).is_none(), "{name}");
            assert!(reader.settle(&d3d, 1_100.0).expect(name).as_deref() == Some(&image), "{name}");
        }
    }

    #[test]
    fn a_monitor_that_changes_its_size_is_seen_whole() {
        for (name, d3d) in cards() {
            let mut reader = Reader::default();
            let big = page(1920, 1080, 0);
            assert!(reader.look(&d3d, &in_card(&d3d, &big), all_of(&big), 0.0).expect(name).is_some());
            // The buffers are still the ones from before: the screen is only a corner of them.
            let content = SizeInt32 { Width: 1280, Height: 720 };
            let corner = reader.look(&d3d, &in_card(&d3d, &big), content, 16.0).expect(name);
            assert!(corner.as_deref() == Some(&big.crop(0, 0, 1280, 720)), "{name}");
            for (w, h) in [(1280, 720), (1080, 1920), (400, 300), (3840, 2160)] {
                let image = page(w, h, 0);
                let seen = reader.look(&d3d, &in_card(&d3d, &image), all_of(&image), 33.0).expect(name);
                assert!(seen.as_deref() == Some(&image), "{name}: {w}x{h}");
            }
        }
    }

    /// The processor that this program has used, in milliseconds.
    fn processor_ms() -> f64 {
        let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the process itself, and valid output pointers.
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut ended, &mut kernel, &mut user) }.expect("times");
        [kernel, user].iter().map(|t| f64::from(t.dwHighDateTime) * 4_294_967_296.0 + f64::from(t.dwLowDateTime)).sum::<f64>() / 10_000.0
    }

    /// `cargo test --release what_a_frame_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_a_frame_costs() {
        const TIMES: usize = 300;
        // Without optimizations each one takes much longer, and the ones that fit in this are enough.
        const MOST_MS: f64 = 2_000.0;
        for (card, d3d) in cards() {
            for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
                let pages = [page(w, h, 0), page(w, h, 7)];
                let frames = pages.each_ref().map(|image| in_card(&d3d, image));
                let (content, rect) = (all_of(&pages[0]), Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
                let motion = Motion::default();
                let for_the_model = |image: Arc<Bgra>, i: usize| motion.observe(&Frame::from_capture(image, rect, i as f64));
                let ms = |name: &str, run: &mut dyn FnMut(usize)| {
                    let (used, start, mut times) = (processor_ms(), now_ms(), 0);
                    while times < TIMES && now_ms() - start < MOST_MS {
                        run(times);
                        times += 1;
                    }
                    let each = [processor_ms() - used, now_ms() - start].map(|ms| ms / times as f64);
                    println!("{card} {w}x{h} {name}: {:.2} ms of processor, {:.2} ms, {times} times", each[0], each[1]);
                };
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: a texture of our device.
                unsafe { frames[0].GetDesc(&mut desc) };
                ms("read whole each time, as before", &mut |i| {
                    let mut copies = Copies::of(&d3d, &desc).expect("a texture");
                    let mut image = InCard { d3d: &d3d, copies: &mut copies, texture: Some(&frames[0]), size: (w, h) };
                    for_the_model(Arc::new(image.whole(Vec::new()).expect("whole")), i);
                });
                let mut reader = Reader::default();
                let mut look = |which: usize, i: usize| {
                    if let Some(image) = reader.look(&d3d, &frames[which], content, 16.0 * i as f64).expect("look") {
                        for_the_model(image, i);
                    }
                };
                ms("like the last one", &mut |i| look(0, i));
                ms("another one", &mut |i| look(i % 2, i));
            }
        }
    }
}
