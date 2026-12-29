//! Capture d'un écran par Windows, curseur compris, sur la carte graphique qui encode.
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{BOOL, Interface, factory};

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Nom stable donné par Windows, par exemple `\\.\DISPLAY1`.
    pub id: String,
    pub label: String,
    pub main: bool,
    handle: isize,
    left: i32,
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` désigne le vecteur de l'appelant, vivant pendant l'énumération.
        let out = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: la structure étendue commence par MONITORINFO et annonce sa taille.
        if unsafe { GetMonitorInfoW(h, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let main = info.monitorInfo.dwFlags & 1 != 0;
            out.push(Monitor {
                id: String::from_utf16_lossy(&info.szDevice[..end]),
                label: format!("{} × {}{}", r.right - r.left, r.bottom - r.top, if main { ", écran principal" } else { "" }),
                main,
                handle: h.0 as isize,
                left: r.left,
            });
        }
        true.into()
    }
    let mut all: Vec<Monitor> = vec![];
    // SAFETY: `each` ne garde pas le pointeur après l'appel.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut all as isize)) };
    all.sort_by_key(|m| m.left);
    all
}

/// Une image gardée, une en cours de lecture, deux pour que Windows livre toujours la plus fraîche.
const BUFFERS: i32 = 4;

pub struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: SizeInt32,
}

pub struct Frame {
    pub texture: ID3D11Texture2D,
    /// Instant de composition par Windows, parfois annoncé un peu en avance, en millisecondes de l'horloge système.
    pub at: f64,
    _keep: windows::Graphics::Capture::Direct3D11CaptureFrame,
}

impl Capture {
    pub fn start(m: &Monitor, device: &ID3D11Device) -> windows::core::Result<Self> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: appels COM avec des objets valides ; un écran débranché rend une erreur.
        let (item, device): (GraphicsCaptureItem, IDirect3DDevice) = unsafe {
            (interop.CreateForMonitor(HMONITOR(m.handle as _))?, CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?)
        };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // Réglages récents : leur absence n'empêche pas la capture.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { duration: 50_000 });
        session.StartCapture()?;
        Ok(Self { pool, session, device, size })
    }

    /// Image la plus récente, `None` si l'écran n'a pas changé depuis le dernier appel.
    pub fn latest(&mut self) -> windows::core::Result<Option<Frame>> {
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            last = Some(f);
        }
        let Some(f) = last else { return Ok(None) };
        let size = f.ContentSize()?;
        if size != self.size {
            self.size = size;
            drop(f);
            self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, size)?;
            return Ok(None);
        }
        let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
        // SAFETY: la surface d'une image capturée est une texture D3D11.
        let texture = unsafe { access.GetInterface::<ID3D11Texture2D>()? };
        Ok(Some(Frame { texture, at: (f.SystemRelativeTime()?.duration as f64 / 1e4).min(crate::stream::now_ms()), _keep: f }))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
