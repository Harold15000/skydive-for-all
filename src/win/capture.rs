//! The screen: Windows.Graphics.Capture of the monitor under the pointer. Based on `win/capture.rs` from the Freefall
//! client for Windows (MIT): own D3D11 device, a thread-free frame pool and copy to the CPU.
//!
//! Windows only sends a frame when something changes. Each one carries the time it was composed; if none is new when
//! checked, the screen is considered known until shortly before that check (the time it takes for a change to be
//! composed and arrive). Capture opens when requested (`wake`, or the brain looking) and closes itself 15 s after the
//! last use; while open, Windows shows its yellow border.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::Interface;

use super::ensure_com;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::motion::Motion;
use crate::core::screen::{Bgra, Frame, FrameSource};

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
    fn new() -> Result<D3d, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: valid output pointers during the call.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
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

    fn read(&self, texture: &ID3D11Texture2D, size: SizeInt32) -> Result<Bgra, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the staging texture is created, copied, mapped and unmapped on this thread, and only read while
        // mapped.
        unsafe {
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging: Option<ID3D11Texture2D> = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut staging)).map_err(err("staging texture"))?;
            let staging = staging.ok_or("capture: no staging texture")?;
            self.context.CopyResource(&staging, texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(err("map"))?;
            let w = (size.Width.max(1) as u32).min(desc.Width);
            let h = (size.Height.max(1) as u32).min(desc.Height);
            let pitch = mapped.RowPitch as usize;
            let row = w as usize * 4;
            // D3D11 guarantees `pitch` bytes per row except for the last one, which may end right after its pixels.
            let img = if mapped.pData.is_null() || h == 0 || row == 0 || pitch < row {
                Err("capture: short read".to_string())
            } else {
                let len = pitch * (h as usize - 1) + row;
                let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, len);
                Ok(Bgra::from_rows(w, h, pitch, bytes))
            };
            self.context.Unmap(&staging, 0);
            img
        }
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

#[derive(Clone, Copy, PartialEq)]
struct Monitor {
    handle: HMONITOR,
    rect: Rect,
}

fn monitor_info(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a monitor and a structure with its size.
    if !unsafe { GetMonitorInfoW(handle, &mut info) }.as_bool() {
        return None;
    }
    let r = info.rcMonitor;
    Some(Monitor {
        handle,
        rect: Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64),
    })
}

/// The monitor rectangle where the pointer is, in screen pixels.
pub fn pointer_display() -> Option<Rect> {
    monitor_under_pointer().map(|m| m.rect)
}

/// The monitor where the pointer is (the primary one if unknown).
fn monitor_under_pointer() -> Option<Monitor> {
    let mut at = POINT::default();
    // SAFETY: side-effect-free reads.
    let handle = unsafe {
        let _ = GetCursorPos(&mut at);
        MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY)
    };
    monitor_info(handle)
}

/// An open capture of a monitor.
struct Stream {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    monitor: Monitor,
    /// It has sent its first frame: until then, the previous image says nothing about the current screen.
    delivered: bool,
}

impl Stream {
    fn open(d3d: &D3d, monitor: Monitor) -> Result<Stream, String> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(err("interop"))?;
        // SAFETY: a monitor from EnumDisplayMonitors / MonitorFromPoint.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor.handle) }.map_err(err("monitor item"))?;
        let size = item.Size().map_err(err("size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMAT, 2, size).map_err(err("frame pool"))?;
        let session = pool.CreateCaptureSession(&item).map_err(err("session"))?;
        // The pointer is not in the image: the model sees the screen, not where the app left the mouse.
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture().map_err(err("start"))?;
        Ok(Stream { pool, session, size, monitor, delivered: false })
    }

    /// The newest frame Windows left, read, with the time it was composed. None if there is no new one.
    fn next(&mut self, d3d: &D3d) -> Result<Option<(Bgra, f64)>, String> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(f) = newest else { return Ok(None) };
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
        let img = d3d.read(&texture, content);
        let _ = f.Close();
        if content.Width != self.size.Width || content.Height != self.size.Height {
            // The monitor changed size: new buffers for what comes next.
            self.pool.Recreate(&d3d.winrt, FORMAT, 2, content).map_err(err("recreate"))?;
            self.size = content;
        }
        let img = img?;
        self.delivered = true;
        Ok(Some((img, composed)))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct Shared {
    latest: Mutex<Option<Arc<Frame>>>,
    /// What moves only in the capture (a video): the guards do not count it as a change.
    motion: Arc<Motion>,
    checked_at: AtomicU64,
    wanted_until: AtomicU64,
    display: Mutex<Rect>,
    /// It needs to be checked now (open, or switch to the pointer's monitor).
    woken: Mutex<bool>,
    signal: Condvar,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn wanted_until(&self) -> f64 {
        f64::from_bits(self.wanted_until.load(Ordering::SeqCst))
    }
}

pub struct WinFrames {
    shared: Arc<Shared>,
}

impl WinFrames {
    /// Starts the capture thread, closed until someone requests it. Fails if Windows cannot capture here (for
    /// example, in SSH session 0).
    pub fn start() -> Result<Arc<WinFrames>, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("Windows.Graphics.Capture is not available in this session".into());
        }
        let first = monitor_under_pointer().ok_or("capture: no monitor")?;
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            motion: Arc::default(),
            checked_at: AtomicU64::new(0f64.to_bits()),
            wanted_until: AtomicU64::new(0f64.to_bits()),
            display: Mutex::new(first.rect),
            woken: Mutex::new(false),
            signal: Condvar::new(),
            error: Mutex::new(None),
        });
        let inner = shared.clone();
        std::thread::Builder::new()
            .name("capture".into())
            .spawn(move || run(inner))
            .map_err(|e| format!("capture: {e}"))?;
        Ok(Arc::new(WinFrames { shared }))
    }

    /// The bounds of the captured monitor, in virtual desktop pixels.
    pub fn display(&self) -> Rect {
        *self.shared.display.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Someone is using the screen: the capture stays open a bit longer, and opens if it was closed.
    fn keep(&self, wake: bool) {
        let now = now_ms();
        let was = self.shared.wanted_until();
        self.shared.wanted_until.store((now + IDLE_CLOSE_MS).to_bits(), Ordering::SeqCst);
        if wake || was < now {
            *self.shared.woken.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.shared.signal.notify_all();
        }
    }
}

impl FrameSource for WinFrames {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.keep(false);
        self.shared.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn checked_at(&self) -> f64 {
        self.keep(false);
        f64::from_bits(self.shared.checked_at.load(Ordering::SeqCst))
    }

    fn wake(&self) {
        self.keep(true);
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        Some(self.shared.motion.clone())
    }
}

fn run(shared: Arc<Shared>) {
    ensure_com();
    let d3d = match D3d::new() {
        Ok(d) => d,
        Err(e) => {
            *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
            return;
        }
    };
    let mut stream: Option<Stream> = None;
    let mut layout_checked = 0.0;
    loop {
        let now = now_ms();
        if now > shared.wanted_until() {
            // No one is using it: it closes (and the yellow border goes away) until requested.
            stream = None;
            let mut woken = shared.woken.lock().unwrap_or_else(|e| e.into_inner());
            while !*woken {
                woken = shared.signal.wait_timeout(woken, Duration::from_secs(1)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            continue;
        }
        let woken = std::mem::take(&mut *shared.woken.lock().unwrap_or_else(|e| e.into_inner()));
        if woken || now - layout_checked > LAYOUT_CHECK_MS {
            layout_checked = now;
            // At startup, the pointer monitor; if the open monitor moved or resized, again.
            let wanted = if woken || stream.is_none() { monitor_under_pointer() } else { stream.as_ref().and_then(|s| monitor_info(s.monitor.handle)) };
            if wanted.is_some() && wanted != stream.as_ref().map(|s| s.monitor) {
                stream = None;
            }
            if stream.is_none() {
                match wanted.map(|m| Stream::open(&d3d, m)) {
                    Some(Ok(s)) => {
                        *shared.display.lock().unwrap_or_else(|e| e.into_inner()) = s.monitor.rect;
                        *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        shared.motion.awake(now_ms());
                        stream = Some(s);
                    }
                    Some(Err(e)) => {
                        *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                        sleep_ms(500.0);
                        continue;
                    }
                    None => {
                        sleep_ms(500.0);
                        continue;
                    }
                }
            }
        }
        let Some(s) = stream.as_mut() else { continue };
        let looked = now_ms();
        match s.next(&d3d) {
            Ok(Some((img, composed))) => {
                let frame = Arc::new(Frame::from_capture(img, s.monitor.rect, composed));
                shared.motion.observe(&frame);
                *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
                let checked = composed.max(looked - LAG_MS);
                shared.checked_at.store(checked.to_bits(), Ordering::SeqCst);
            }
            Ok(None) => {
                // No changes: only counts if this capture already sent its image.
                if s.delivered {
                    let checked = f64::from_bits(shared.checked_at.load(Ordering::SeqCst)).max(looked - LAG_MS);
                    shared.checked_at.store(checked.to_bits(), Ordering::SeqCst);
                }
            }
            Err(e) => {
                *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                stream = None;
                sleep_ms(200.0);
                continue;
            }
        }
        let spent = now_ms() - looked;
        if spent < POLL_MS {
            sleep_ms(POLL_MS - spent);
        }
    }
}
