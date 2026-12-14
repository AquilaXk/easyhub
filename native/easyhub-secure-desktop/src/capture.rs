//! Screen capture via GDI `BitBlt` + `GetDIBits`.
//!
//! Capture-API decision (see docs/ipc-spec.md for the full rationale): this
//! helper captures with GDI, not DXGI Desktop Duplication. DXGI is faster and
//! supports dirty regions, but an `IDXGIOutputDuplication` is bound to the
//! desktop it was created on and returns `DXGI_ERROR_ACCESS_LOST` the instant
//! the session switches to the secure desktop; recreating it against the
//! `Winlogon` desktop is not supported, so the UAC / lock screen — the whole
//! point of this component — cannot be captured that way. GDI `BitBlt` from a
//! `CreateDCW("DISPLAY")` DC follows the calling thread's attached desktop, so
//! once the thread is attached to the input desktop (see [`crate::desktop`]) it
//! captures `Default` and `Winlogon` with the same code path. The WebRTC transport
//! may layer DXGI on top for the `Default` desktop as a performance
//! optimization; GDI remains the mandatory secure-desktop path.
//!
//! Frames are top-down 32-bit BGRA. GDI exposes no cheap dirty-region
//! information, so every frame is a full-frame update (empty `dirty`).

use std::io;

use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCW, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits,
    HBITMAP, HDC, HGDIOBJ, ROP_CODE, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
use windows::core::PCWSTR;

use crate::winutil::wide;

/// A captured BGRA image of the virtual screen.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Bytes per row; 32-bit BGRA is inherently DWORD-aligned, so `width * 4`.
    pub stride: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub pixels: Vec<u8>,
}

/// Origin and size of the virtual screen in physical pixels.
pub fn virtual_screen_rect() -> (i32, i32, u32, u32) {
    // SAFETY: `GetSystemMetrics` takes only system metric constants and returns integer screen dimensions.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        )
    }
}

struct GdiCapture {
    screen_dc: HDC,
    mem_dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl GdiCapture {
    /// # Safety
    /// Caller must invoke on a thread attached to a valid desktop with positive `width` and `height`.
    unsafe fn open(width: i32, height: i32) -> io::Result<Self> {
        let display = wide("DISPLAY");
        // SAFETY: caller guarantees this thread is attached to a valid desktop with positive `width` and `height`; partially created handles are cleaned up on error.
        unsafe {
            let screen_dc = CreateDCW(PCWSTR(display.as_ptr()), PCWSTR::null(), PCWSTR::null(), None);
            if screen_dc.is_invalid() {
                return Err(io::Error::other("CreateDCW(DISPLAY) failed"));
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = DeleteDC(screen_dc);
                return Err(io::Error::other("CreateCompatibleDC failed"));
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
            if bitmap.is_invalid() {
                let _ = DeleteDC(mem_dc);
                let _ = DeleteDC(screen_dc);
                return Err(io::Error::other("CreateCompatibleBitmap failed"));
            }
            let previous = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            Ok(GdiCapture { screen_dc, mem_dc, bitmap, previous })
        }
    }
}

impl Drop for GdiCapture {
    fn drop(&mut self) {
        // SAFETY: All GDI handles were created together in `GdiCapture::open`; restoring `previous` before deleting `bitmap`, `mem_dc`, and `screen_dc` satisfies GDI teardown rules.
        unsafe {
            SelectObject(self.mem_dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.mem_dc);
            let _ = DeleteDC(self.screen_dc);
        }
    }
}

/// A borrowed view of a captured BGRA frame backed by [`ScreenCapturer`]'s
/// reusable pixel buffer.
pub struct CapturedFrame<'a> {
    pub width: u32,
    pub height: u32,
    /// Bytes per row; 32-bit BGRA is inherently DWORD-aligned, so `width * 4`.
    pub stride: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub pixels: &'a [u8],
}

/// Reusable GDI capture context that caches the display DC, memory DC, bitmap,
/// and pixel buffer across same-size frames on the same attached desktop.
/// Call [`invalidate`](Self::invalidate) whenever the thread switches desktops.
#[derive(Default)]
pub struct ScreenCapturer {
    gdi: Option<CachedGdi>,
    pixels: Vec<u8>,
}

struct CachedGdi {
    width: i32,
    height: i32,
    inner: GdiCapture,
}

impl ScreenCapturer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Release cached GDI handles (must be called after desktop switch or detach).
    pub fn invalidate(&mut self) {
        self.gdi = None;
    }

    /// Capture the whole virtual screen into the reused pixel buffer.
    pub fn capture(&mut self) -> io::Result<CapturedFrame<'_>> {
        // SAFETY: `width`/`height` are clamped to `>= 1`, `CachedGdi` owns and releases all GDI handles on drop/invalidation, and `self.pixels` is sized to `stride * height` matching the 32-bit BGRA `BITMAPINFO` passed to `GetDIBits`.
        unsafe {
            let origin_x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let origin_y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
            let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

            let matches = self.gdi.as_ref().is_some_and(|cached| cached.width == width && cached.height == height);
            if !matches {
                self.gdi = None;
                let inner = GdiCapture::open(width, height)?;
                self.gdi = Some(CachedGdi { width, height, inner });
            }
            let (screen_dc, mem_dc, bitmap) = {
                let gdi = &self.gdi.as_ref().expect("GDI capture initialized").inner;
                (gdi.screen_dc, gdi.mem_dc, gdi.bitmap)
            };

            // CAPTUREBLT includes layered (WS_EX_LAYERED) windows in the copy
            // (https://learn.microsoft.com/windows/win32/api/wingdi/nf-wingdi-bitblt);
            // without it, layered UI such as parts of the sign-in and consent
            // screens is missing from the frame. Known cost: on some systems the
            // mouse cursor flickers while CAPTUREBLT copies are taken.
            let blt = BitBlt(mem_dc, 0, 0, width, height, Some(screen_dc), origin_x, origin_y, ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0));
            if blt.is_err() {
                self.gdi = None;
                return Err(io::Error::new(io::ErrorKind::Other, "BitBlt failed"));
            }

            let stride = (width as u32) * 4;
            let needed = stride as usize * height as usize;
            self.pixels.resize(needed, 0);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative height requests a top-down image, so row 0 is the
                    // top row and the BGRA buffer matches the wire layout directly.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0, // BI_RGB
                    ..Default::default()
                },
                ..Default::default()
            };
            let scanlines = GetDIBits(mem_dc, bitmap, 0, height as u32, Some(self.pixels.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
            if scanlines == 0 {
                self.gdi = None;
                return Err(io::Error::new(io::ErrorKind::Other, "GetDIBits returned no scanlines"));
            }

            Ok(CapturedFrame { width: width as u32, height: height as u32, stride, origin_x, origin_y, pixels: &self.pixels })
        }
    }
}

/// Capture the whole virtual screen (all monitors) from the thread's current
/// desktop. Must be called with the thread attached to the input desktop.
pub fn capture_virtual_screen() -> io::Result<Frame> {
    let mut capturer = ScreenCapturer::new();
    let frame = capturer.capture()?;
    let (width, height, stride, origin_x, origin_y) = (frame.width, frame.height, frame.stride, frame.origin_x, frame.origin_y);
    Ok(Frame { width, height, stride, origin_x, origin_y, pixels: capturer.pixels })
}
