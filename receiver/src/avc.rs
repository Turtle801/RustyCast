//! Décodage H.264 par la bibliothèque de FFmpeg installée sur le récepteur. Le programme `ffmpeg`
//! garde une à deux images en attente entre ses étapes : ici, chaque image sort dès qu'elle est lue.
use anyhow::{Context, bail};
use std::ffi::{CStr, c_char, c_int, c_void};

type Ptr = *mut c_void;

/// Début de `AVFrame`, identique depuis FFmpeg 0.x ; la suite n'est jamais lue.
#[repr(C)]
struct RawFrame { data: [*const u8; 8], stride: [c_int; 8], extended: Ptr, width: c_int, height: c_int, samples: c_int, format: c_int }
/// Début de `AVPacket`.
#[repr(C)]
struct RawPacket { buf: Ptr, pts: i64, dts: i64, data: *const u8, size: c_int }

struct Api {
    send: unsafe extern "C" fn(Ptr, *const RawPacket) -> c_int,
    receive: unsafe extern "C" fn(Ptr, *mut RawFrame) -> c_int,
    free_context: unsafe extern "C" fn(*mut Ptr),
    free_frame: unsafe extern "C" fn(*mut *mut RawFrame),
    free_packet: unsafe extern "C" fn(*mut *mut RawPacket),
}

pub struct Decoder { api: Api, context: Ptr, frame: *mut RawFrame, packet: *mut RawPacket }
// SAFETY: un décodeur n'appartient qu'à un fil à la fois ; FFmpeg n'exige rien de plus.
unsafe impl Send for Decoder {}

/// Image décodée : trois plans yuv420p, chacun avec sa longueur de ligne.
#[derive(Clone, Copy)]
pub struct Image<'a> { pub y: (&'a [u8], usize), pub u: (&'a [u8], usize), pub v: (&'a [u8], usize), pub w: usize, pub h: usize }

fn open(name: &CStr) -> anyhow::Result<Ptr> {
    // SAFETY: chargement d'une bibliothèque du système, gardée jusqu'à la fin du programme.
    let l = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
    if l.is_null() { bail!("{} introuvable", name.to_string_lossy()) }
    Ok(l)
}

/// # Safety
/// `F` doit être le type exact de la fonction nommée.
unsafe fn find<F: Copy>(lib: Ptr, name: &CStr) -> anyhow::Result<F> {
    const { assert!(size_of::<F>() == size_of::<Ptr>()) };
    // SAFETY: bibliothèque ouverte ; le type est garanti par l'appelant.
    unsafe {
        let f = libc::dlsym(lib, name.as_ptr());
        if f.is_null() { bail!("{} absent", name.to_string_lossy()) }
        Ok(std::mem::transmute_copy(&f))
    }
}

impl Decoder {
    pub fn new() -> anyhow::Result<Self> {
        // Version de Debian 13 : une autre pourrait avoir d'autres structures.
        let (util, codec) = (open(c"libavutil.so.59")?, open(c"libavcodec.so.61")?);
        // SAFETY: signatures de l'en-tête public de FFmpeg 7.1.
        unsafe {
            let api = Api {
                send: find(codec, c"avcodec_send_packet")?, receive: find(codec, c"avcodec_receive_frame")?,
                free_context: find(codec, c"avcodec_free_context")?, free_frame: find(util, c"av_frame_free")?, free_packet: find(codec, c"av_packet_free")?,
            };
            let quiet: unsafe extern "C" fn(c_int) = find(util, c"av_log_set_level")?;
            quiet(8);
            let by_name: unsafe extern "C" fn(*const c_char) -> Ptr = find(codec, c"avcodec_find_decoder_by_name")?;
            let alloc: unsafe extern "C" fn(Ptr) -> Ptr = find(codec, c"avcodec_alloc_context3")?;
            let start: unsafe extern "C" fn(Ptr, Ptr, Ptr) -> c_int = find(codec, c"avcodec_open2")?;
            let set: unsafe extern "C" fn(Ptr, *const c_char, *const c_char, c_int) -> c_int = find(util, c"av_opt_set")?;
            let new_frame: unsafe extern "C" fn() -> *mut RawFrame = find(util, c"av_frame_alloc")?;
            let new_packet: unsafe extern "C" fn() -> *mut RawPacket = find(codec, c"av_packet_alloc")?;
            let h264 = by_name(c"h264".as_ptr());
            if h264.is_null() { bail!("décodeur H.264 absent") }
            let d = Self { api, context: alloc(h264), frame: new_frame(), packet: new_packet() };
            if d.context.is_null() || d.frame.is_null() || d.packet.is_null() { bail!("mémoire insuffisante") }
            for (k, v) in [(c"flags", c"low_delay"), (c"threads", c"2"), (c"thread_type", c"slice")] {
                if set(d.context, k.as_ptr(), v.as_ptr(), 0) < 0 { bail!("réglage {} refusé", k.to_string_lossy()) }
            }
            if start(d.context, h264, std::ptr::null_mut()) < 0 { bail!("décodeur H.264 inutilisable") }
            Ok(d)
        }
    }

    /// Décode une image complète. `None` si elle est illisible : la suivante peut l'être.
    pub fn decode(&mut self, data: &[u8]) -> anyhow::Result<Option<Image<'_>>> {
        let size = c_int::try_from(data.len()).context("image trop grosse")?;
        // SAFETY: sans `buf`, FFmpeg recopie `data` avant de rendre la main. Les plans rendus restent
        // valides jusqu'à l'appel suivant, que l'emprunt de `self` interdit entre-temps.
        unsafe {
            ((*self.packet).data, (*self.packet).size) = (data.as_ptr(), size);
            let sent = (self.api.send)(self.context, self.packet);
            ((*self.packet).data, (*self.packet).size) = (std::ptr::null(), 0);
            if sent < 0 || (self.api.receive)(self.context, self.frame) < 0 { return Ok(None) }
            let f = &*self.frame;
            // 0 : yuv420p, 12 : la même en plage complète.
            if !matches!(f.format, 0 | 12) || f.width <= 0 || f.height <= 0 || f.stride[..3].iter().any(|&s| s <= 0) { bail!("format d'image inattendu") }
            let (w, h) = (f.width as usize, f.height as usize);
            let plane = |i: usize, w: usize, h: usize| (std::slice::from_raw_parts(f.data[i], f.stride[i] as usize * (h - 1) + w), f.stride[i] as usize);
            Ok(Some(Image { y: plane(0, w, h), u: plane(1, w.div_ceil(2), h.div_ceil(2)), v: plane(2, w.div_ceil(2), h.div_ceil(2)), w, h }))
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: objets créés dans `new` ; ces fonctions acceptent aussi les pointeurs nuls.
        unsafe {
            (self.api.free_frame)(&mut self.frame);
            (self.api.free_packet)(&mut self.packet);
            (self.api.free_context)(&mut self.context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_image_comes_out_at_once() {
        // Trois images 32x32 noires puis grises, produites par ffmpeg sur la machine d'essai.
        let out = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "color=gray:s=32x32:r=25:d=0.2", "-c:v", "libx264", "-tune", "zerolatency", "-x264-params", "aud=1:keyint=1", "-pix_fmt", "yuv420p", "-f", "h264", "-"])
            .output().unwrap().stdout;
        let cuts: Vec<usize> = out.windows(5).enumerate().filter(|(_, w)| *w == [0, 0, 0, 1, 9]).map(|(i, _)| i).chain([out.len()]).collect();
        assert_eq!(cuts.len(), 6);
        let mut d = Decoder::new().unwrap();
        assert!(d.decode(b"n'importe quoi").unwrap().is_none());
        for c in cuts.windows(2) {
            let p = d.decode(&out[c[0]..c[1]]).unwrap().expect("une image par paquet");
            assert_eq!((p.w, p.h), (32, 32));
            assert!((120..=130).contains(&p.y.0[p.y.1 * 31 + 31]) && p.u.0[0].abs_diff(128) < 3);
        }
    }
}
