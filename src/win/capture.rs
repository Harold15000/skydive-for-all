//! The screen: Windows.Graphics.Capture of each monitor. Based on `win/capture.rs` from the Freefall client for Windows
//! (MIT): own D3D11 device, a thread-free frame pool and copy to the CPU.
//!
//! Windows only sends a frame when something changes. Each one carries the time it was composed; if none is new when
//! checked, the screen is considered known until shortly before that check (the time it takes for a change to be
//! composed and arrive). The capture of a monitor opens when requested (`wake`, or the brain looking) and closes itself
//! 15 s after the last use; while open, Windows shows its yellow border.

use std::sync::Arc;

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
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

/// An open capture of a monitor.
struct Stream {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    monitor: HMONITOR,
    /// It has sent its first frame: until then, the previous image says nothing about the current screen.
    delivered: bool,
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
        let Some(f) = newest else {
            // After the graphics driver starts again, no more come: that is not a screen where nothing changes.
            // SAFETY: a read on our own device.
            unsafe { d3d.device.GetDeviceRemovedReason() }.map_err(err("the device was lost"))?;
            return Ok(None);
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
    let device = || D3d::new().inspect_err(|e| shared.set_error(Some(e.clone())));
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
                Ok(Some((image, composed))) => shared.show(image, composed, composed.max(looked - LAG_MS)),
                // No changes: only counts if this capture already sent its image.
                Ok(None) => {
                    if s.delivered {
                        shared.checked(looked - LAG_MS);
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
