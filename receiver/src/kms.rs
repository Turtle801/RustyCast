//! Affichage direct par le noyau (DRM), dans le plan vidéo matériel. mpv passe par OpenGL, trop
//! lent sur ce GPU : ici l'image décodée est seulement recopiée, et le matériel la convertit.
use crate::avc::Image;
use std::fs::File;
use std::io::{Error, Result};
use std::os::fd::AsRawFd;

#[repr(C)]
#[derive(Default)]
struct Resources { ptr: [u64; 4], n: [u32; 4], limits: [u32; 4] }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Mode { clock: u32, h: [u16; 5], v: [u16; 5], refresh: u32, flags: u32, kind: u32, name: [u8; 32] }
#[repr(C)]
#[derive(Default)]
struct Connector { ptr: [u64; 4], modes: u32, props: u32, encoders: u32, encoder: u32, id: u32, kind: u32, kind_id: u32, state: u32, mm: [u32; 2], subpixel: u32, pad: u32 }
#[repr(C)]
#[derive(Default)]
struct Encoder { id: u32, kind: u32, crtc: u32, crtcs: u32, clones: u32 }
#[repr(C)]
struct Crtc { connectors: u64, n: u32, id: u32, fb: u32, x: u32, y: u32, gamma: u32, valid: u32, mode: Mode }
#[repr(C)]
#[derive(Default)]
struct Dumb { h: u32, w: u32, bpp: u32, flags: u32, handle: u32, pitch: u32, size: u64 }
#[repr(C)]
#[derive(Default)]
struct MapDumb { handle: u32, pad: u32, offset: u64 }
#[repr(C)]
#[derive(Default)]
struct Framebuffer { id: u32, w: u32, h: u32, format: u32, flags: u32, handles: [u32; 4], pitches: [u32; 4], offsets: [u32; 4], pad: u32, modifiers: [u64; 4] }
#[repr(C)]
#[derive(Default)]
struct Planes { ptr: u64, n: u32, pad: u32 }
#[repr(C)]
#[derive(Default)]
struct Plane { id: u32, crtc: u32, fb: u32, crtcs: u32, gamma: u32, n: u32, formats: u64 }
#[repr(C)]
struct SetPlane { id: u32, crtc: u32, fb: u32, flags: u32, x: i32, y: i32, w: u32, h: u32, sx: u32, sy: u32, sh: u32, sw: u32 }
#[repr(C)]
#[derive(Default)]
struct Vblank { kind: u32, seq: u32, sec: i64, usec: i64 }

const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const XR24: u32 = u32::from_le_bytes(*b"XR24");
const INTERLACED: u32 = 16;

fn call<T>(card: &File, nr: u32, arg: &mut T) -> Result<()> {
    let request = 3u32 << 30 | (size_of::<T>() as u32) << 16 | 0x64 << 8 | nr;
    loop {
        // SAFETY: chaque T ci-dessus reprend la structure du noyau pour cette commande, et les
        // tableaux qu'elle désigne ont la taille annoncée.
        if unsafe { libc::ioctl(card.as_raw_fd(), request as _, &raw mut *arg) } == 0 {
            return Ok(());
        }
        let e = Error::last_os_error();
        if e.raw_os_error() != Some(libc::EINTR) {
            return Err(e);
        }
    }
}

fn missing(what: &str) -> Error {
    Error::other(what.to_string())
}

/// Numéro de type du noyau et rang, pour un nom comme "HDMI-A-1".
fn connector_kind(name: &str) -> Option<(u32, u32)> {
    let (kind, rank) = name.rsplit_once('-')?;
    let kind = match kind {
        "VGA" => 1, "DVI-I" => 2, "DVI-D" => 3, "LVDS" => 7, "DP" => 10, "HDMI-A" => 11, "HDMI-B" => 12, "eDP" => 14,
        _ => return None,
    };
    Some((kind, rank.parse().ok()?))
}

/// Le 1080p à la cadence de la diffusion si l'écran l'accepte, sinon à 60 Hz, sinon son mode préféré.
fn pick(modes: &[Mode], fps: u32) -> Option<Mode> {
    let full = |hz: u32| modes.iter().find(|m| m.h[0] == 1920 && m.v[0] == 1080 && m.refresh == hz && m.flags & INTERLACED == 0);
    full(fps).filter(|_| fps >= 50).or_else(|| full(60)).or(modes.first()).copied()
}

/// Plus grand rectangle centré qui garde les proportions de l'image.
fn fit(w: u32, h: u32, sw: u32, sh: u32) -> (i32, i32, u32, u32) {
    let (dw, dh) = if w * sh > sw * h { (sw, sw * h / w) } else { (sh * w / h, sh) };
    (((sw - dw) / 2) as i32, ((sh - dh) / 2) as i32, dw, dh)
}

struct Buffer { fb: u32, ptr: *mut u8, pitch: usize, size: usize }

pub struct Kms {
    card: File,
    crtc: u32,
    pipe: u32,
    plane: u32,
    w: usize,
    h: usize,
    area: (i32, i32, u32, u32),
    buffers: Vec<Buffer>,
}
// SAFETY: les tampons appartiennent à Kms jusqu'à sa destruction, et l'appelant de `write` et de
// `show` n'utilise jamais le même tampon dans deux fils à la fois.
unsafe impl Send for Kms {}
unsafe impl Sync for Kms {}

pub const BUFFERS: usize = 4;

impl Kms {
    pub fn open(connector: &str, w: usize, h: usize, fps: u32) -> Result<Self> {
        // Sur les cartes ARM, la sortie HDMI peut être portée par card1 ou card2.
        let card_name = std::fs::read_dir("/sys/class/drm")?.flatten().find_map(|entry|{
            let name=entry.file_name().into_string().ok()?;
            let number=name.strip_prefix("card")?.strip_suffix(&format!("-{connector}"))?;
            if number.parse::<u32>().is_ok() && std::fs::read_to_string(entry.path().join("status")).ok()?.trim()=="connected" {
                Some(format!("/dev/dri/card{number}"))
            } else {None}
        }).ok_or_else(||missing("carte DRM introuvable"))?;
        let card = File::options().read(true).write(true).open(card_name)?;
        let mut r = Resources::default();
        call(&card, 0xa0, &mut r)?;
        let mut lists: [Vec<u32>; 4] = std::array::from_fn(|i| vec![0; r.n[i] as usize]);
        for (p, l) in r.ptr.iter_mut().zip(&mut lists) {
            *p = l.as_mut_ptr() as u64;
        }
        call(&card, 0xa0, &mut r)?;
        let [_, crtcs, connectors, _] = lists;

        let kind = connector_kind(connector).ok_or_else(|| missing("sortie inconnue"))?;
        let mut found = None;
        for id in connectors {
            let mut c = Connector { id, ..Default::default() };
            call(&card, 0xa7, &mut c)?;
            if (c.kind, c.kind_id) != kind {
                continue;
            }
            let mut modes = vec![Mode::default(); c.modes as usize];
            let mut encoders = vec![0u32; c.encoders as usize];
            let (mut props, mut values) = (vec![0u32; c.props as usize], vec![0u64; c.props as usize]);
            c.ptr = [encoders.as_mut_ptr() as u64, modes.as_mut_ptr() as u64, props.as_mut_ptr() as u64, values.as_mut_ptr() as u64];
            call(&card, 0xa7, &mut c)?;
            modes.truncate(c.modes as usize);
            found = pick(&modes, fps).zip(encoders.first().copied()).map(|(m, e)| (id, m, e));
        }
        let (mut connector, mode, encoder) = found.ok_or_else(|| missing("écran débranché"))?;
        let mut e = Encoder { id: encoder, ..Default::default() };
        call(&card, 0xa6, &mut e)?;

        let mut p = Planes::default();
        call(&card, 0xb5, &mut p)?;
        let mut ids = vec![0u32; p.n as usize];
        p.ptr = ids.as_mut_ptr() as u64;
        call(&card, 0xb5, &mut p)?;
        let mut choice = None;
        for id in ids {
            let mut p = Plane { id, ..Default::default() };
            call(&card, 0xb6, &mut p)?;
            let mut formats = vec![0u32; p.n as usize];
            p.formats = formats.as_mut_ptr() as u64;
            call(&card, 0xb6, &mut p)?;
            if formats.contains(&YUYV) {
                choice = choice.or((0..crtcs.len()).find(|i| p.crtcs & e.crtcs & 1 << i != 0).map(|i| (i, id)));
            }
        }
        let (pipe, plane) = choice.ok_or_else(|| missing("pas de plan vidéo matériel"))?;

        let (sw, sh) = (u32::from(mode.h[0]), u32::from(mode.v[0]));
        let mut k = Self { card, crtc: crtcs[pipe], pipe: pipe as u32, plane, w, h, area: fit(w as u32, h as u32, sw, sh), buffers: vec![] };
        k.allocate(sw, sh, XR24)?;
        for _ in 0..BUFFERS {
            k.allocate(w as u32, h as u32, YUYV)?;
        }
        let back = k.buffers.remove(0);
        let mut c = Crtc { connectors: &raw mut connector as u64, n: 1, id: k.crtc, fb: back.fb, x: 0, y: 0, gamma: 0, valid: 1, mode };
        k.buffers.push(back);
        call(&k.card, 0xa2, &mut c)?;
        eprintln!("diffusion {w}x{h} sur un écran {sw}x{sh} à {} Hz", mode.refresh);
        Ok(k)
    }

    fn allocate(&mut self, w: u32, h: u32, format: u32) -> Result<()> {
        let mut d = Dumb { h, w, bpp: if format == YUYV { 16 } else { 32 }, ..Default::default() };
        call(&self.card, 0xb2, &mut d)?;
        let mut f = Framebuffer { w, h, format, ..Default::default() };
        (f.handles[0], f.pitches[0]) = (d.handle, d.pitch);
        call(&self.card, 0xb8, &mut f)?;
        let mut m = MapDumb { handle: d.handle, ..Default::default() };
        call(&self.card, 0xb3, &mut m)?;
        let size = d.size as usize;
        // SAFETY: décalage et taille viennent du noyau ; la projection est rendue dans Drop.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, self.card.as_raw_fd(), m.offset as _) };
        if ptr == libc::MAP_FAILED {
            return Err(Error::last_os_error());
        }
        // SAFETY: la projection fait `size` octets.
        unsafe { std::ptr::write_bytes(ptr.cast::<u8>(), 0, size) };
        self.buffers.push(Buffer { fb: f.id, ptr: ptr.cast(), pitch: d.pitch as usize, size });
        Ok(())
    }

    /// Recopie une image décodée dans un tampon qui n'est ni affiché ni en attente.
    pub fn write(&self, i: usize, image: &Image) {
        let b = &self.buffers[i];
        // SAFETY: tampon projeté de `size` octets, aligné sur une page, réservé à cet appel.
        let out = unsafe { std::slice::from_raw_parts_mut(b.ptr, b.size) };
        interleave(image, out, b.pitch);
    }

    /// Affiche le tampon et rend l'heure monotone, en secondes, du dernier balayage.
    pub fn show(&self, i: usize) -> Result<f64> {
        let (x, y, w, h) = self.area;
        let mut p = SetPlane {
            id: self.plane, crtc: self.crtc, fb: self.buffers[i].fb, flags: 0, x, y, w, h,
            sx: 0, sy: 0, sh: (self.h as u32) << 16, sw: (self.w as u32) << 16,
        };
        call(&self.card, 0xb7, &mut p)?;
        let mut v = Vblank { kind: self.pipe << 1, ..Default::default() };
        call(&self.card, 0x3a, &mut v)?;
        Ok(v.sec as f64 + v.usec as f64 / 1e6)
    }
}

impl Drop for Kms {
    fn drop(&mut self) {
        // Sans cela, une projection garderait la carte ouverte et mpv ne pourrait pas reprendre l'écran.
        for b in &self.buffers {
            // SAFETY: projection créée dans `allocate` avec cette taille.
            unsafe { libc::munmap(b.ptr.cast(), b.size) };
        }
    }
}

// Chemin portable pour ARM64 et référence du chemin SSE2.
#[cfg(any(test,not(target_arch="x86_64")))]
fn portable(image:&Image, out:&mut [u8], pitch:usize) {
    let Image { y:(y,ys),u:(u,us),v:(v,vs),w,h }=*image;
    assert!(w.is_multiple_of(2) && pitch>=2*w && out.len()>=pitch*h);
    for row in 0..h {
        let start=row*pitch;
        let line=&mut out[start..start+2*w];
        for (x,pair) in line.chunks_exact_mut(4).enumerate(){
            let luma=row*ys+2*x;
            pair.copy_from_slice(&[y[luma],u[row/2*us+x],y[luma+1],v[row/2*vs+x]]);
        }
    }
}

#[cfg(not(target_arch="x86_64"))]
use self::portable as interleave;

/// yuv420p vers YUYV, sans passer par le cache : la mémoire vidéo n'en a pas.
#[cfg(target_arch="x86_64")]
fn interleave(image: &Image, out: &mut [u8], pitch: usize) {
    use std::arch::x86_64::{_mm_loadl_epi64, _mm_loadu_si128, _mm_sfence, _mm_stream_si128, _mm_unpackhi_epi8, _mm_unpacklo_epi8};
    let Image { y: (y, ys), u: (u, us), v: (v, vs), w, h } = *image;
    assert!(w.is_multiple_of(16) && h.is_multiple_of(2) && h > 0 && ys >= w && us >= w / 2 && vs >= w / 2);
    assert!(y.len() >= ys * (h - 1) + w && u.len() >= us * (h / 2 - 1) + w / 2 && v.len() >= vs * (h / 2 - 1) + w / 2);
    assert!(pitch.is_multiple_of(16) && pitch >= w * 2 && out.len() >= pitch * h && out.as_ptr().addr().is_multiple_of(16));
    for r in 0..h {
        // SAFETY: les tailles et l'alignement sont vérifiés ci-dessus ; SSE2 existe sur tout x86_64.
        unsafe {
            let (yp, up, vp) = (y.as_ptr().add(r * ys), u.as_ptr().add(r / 2 * us), v.as_ptr().add(r / 2 * vs));
            let line = out.as_mut_ptr().add(r * pitch).cast();
            for i in 0..w / 16 {
                let luma = _mm_loadu_si128(yp.add(i * 16).cast());
                let chroma = _mm_unpacklo_epi8(_mm_loadl_epi64(up.add(i * 8).cast()), _mm_loadl_epi64(vp.add(i * 8).cast()));
                _mm_stream_si128(std::ptr::from_mut::<std::arch::x86_64::__m128i>(&mut *line).add(i * 2), _mm_unpacklo_epi8(luma, chroma));
                _mm_stream_si128(std::ptr::from_mut::<std::arch::x86_64::__m128i>(&mut *line).add(i * 2 + 1), _mm_unpackhi_epi8(luma, chroma));
            }
        }
    }
    // SAFETY: simple barrière mémoire.
    unsafe { _mm_sfence() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_land_in_the_right_place() {
        let (w, h, pitch) = (32, 4, 80);
        let image: Vec<u8> = (0..w * h * 3 / 2).map(|i| i as u8).collect();
        let mut out = vec![0u128; pitch * h / 16];
        // SAFETY: même mémoire, vue en octets.
        let out = unsafe { std::slice::from_raw_parts_mut(out.as_mut_ptr().cast::<u8>(), pitch * h) };
        let (y, c) = image.split_at(w * h);
        let (u, v) = c.split_at(w * h / 4);
        interleave(&Image { y: (y, w), u: (u, w / 2), v: (v, w / 2), w, h }, out, pitch);
        for (r, c) in [(0, 0), (1, 5), (2, 16), (3, 31)] {
            let (uv, at) = (r / 2 * w / 2 + c / 2, r * pitch + c * 2);
            assert_eq!(out[at], image[r * w + c]);
            assert_eq!(out[at + 1], image[w * h + if c % 2 == 0 { 0 } else { w * h / 4 } + uv], "{r} {c}");
        }
        assert_eq!(out[64], 0);
        let mut reference=vec![0;pitch*h];
        portable(&Image { y:(y,w),u:(u,w/2),v:(v,w/2),w,h },&mut reference,pitch);
        assert_eq!(out,&reference[..]);
    }

    #[test]
    fn picks_the_matching_mode_and_keeps_the_shape() {
        let m = |w, h, refresh, flags| Mode { h: [w, 0, 0, 0, 0], v: [h, 0, 0, 0, 0], refresh, flags, ..Default::default() };
        let all = [m(1280, 800, 60, 0), m(1920, 1080, 50, INTERLACED), m(1920, 1080, 60, 0), m(1920, 1080, 50, 0), m(1920, 1080, 30, 0)];
        let hz = |l: &[Mode], fps| pick(l, fps).map(|m| (m.h[0], m.refresh, m.flags));
        assert_eq!(hz(&all, 50), Some((1920, 50, 0)));
        assert_eq!(hz(&all[..3], 50), Some((1920, 60, 0)));
        assert_eq!(hz(&all, 30), Some((1920, 60, 0)));
        assert_eq!(hz(&all[..1], 60), Some((1280, 60, 0)));
        assert_eq!(hz(&[], 60), None);
        assert_eq!(fit(1920, 1080, 1920, 1080), (0, 0, 1920, 1080));
        assert_eq!(fit(1920, 1080, 1280, 800), (0, 40, 1280, 720));
        assert_eq!(connector_kind("HDMI-A-1"), Some((11, 1)));
        assert_eq!(connector_kind("x"), None);
    }
}
