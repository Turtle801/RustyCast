//! Encodage H.264 par la carte graphique, via Media Foundation, réglé pour la latence.
use anyhow::{Context, bail};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::{HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};
use windows::core::{GUID, Interface};

/// Débit constant : le mode variable plafonné de l'encodeur AMD rend une image illisible.
const RATE_MODE: u32 = eAVEncCommonRateControlMode_CBR.0 as u32;

pub struct Encoded {
    pub data: Vec<u8>,
    pub key: bool,
    /// Heure de capture donnée à `encode`, absente pour une image répétée.
    pub at: Option<f64>,
}

enum Event {
    NeedInput,
    Output(Encoded),
    Failed(String),
}

pub struct Encoder {
    pub device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    blit: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    source: (u32, u32),
    targets: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    mft: IMFTransform,
    codec: ICodecAPI,
    events: mpsc::Receiver<Event>,
    ready: u32,
    count: i64,
    /// Heures des images en cours d'encodage : elles ressortent dans l'ordre.
    times: VecDeque<Option<f64>>,
    header: Vec<u8>,
    pub name: String,
    size: (u32, u32),
    fps: u32,
}

/// Objet COM utilisable depuis plusieurs fils : l'encodeur matériel l'exige et le garantit.
struct Shared<T>(T);
// SAFETY: l'encodeur asynchrone et ses échantillons sont prévus pour des appels depuis tout fil.
unsafe impl<T> Send for Shared<T> {}

fn wide(size: (u32, u32)) -> u64 {
    u64::from(size.0) << 32 | u64::from(size.1)
}

fn number(v: u32) -> VARIANT {
    let mut x = VARIANT::default();
    // SAFETY: le type annoncé correspond au champ écrit.
    unsafe {
        (*x.Anonymous.Anonymous).vt = VT_UI4;
        (*x.Anonymous.Anonymous).Anonymous.ulVal = v;
    }
    x
}
fn boolean(v: bool) -> VARIANT {
    let mut x = VARIANT::default();
    // SAFETY: le type annoncé correspond au champ écrit.
    unsafe {
        (*x.Anonymous.Anonymous).vt = VT_BOOL;
        (*x.Anonymous.Anonymous).Anonymous.boolVal = v.into();
    }
    x
}

fn device_on(a: &IDXGIAdapter1) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut d, mut c) = (None, None);
    // SAFETY: pointeurs de sortie valides.
    unsafe {
        D3D11CreateDevice(a, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))?;
    }
    let d = d.expect("créé");
    // SAFETY: l'encodeur et la capture utilisent le même périphérique depuis des fils différents.
    unsafe { let _ = d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true); }
    Ok((d, c.expect("créé")))
}

fn hardware_on(luid: LUID) -> windows::core::Result<Vec<(String, IMFActivate)>> {
    let out = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let mut list = vec![];
    // SAFETY: la liste rendue par Windows est lue une fois puis libérée.
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.expect("créés");
        attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, std::slice::from_raw_parts((&raw const luid).cast(), size_of::<LUID>()))?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&out), &attrs, &mut p, &mut n)?;
        for i in 0..n as usize {
            if let Some(a) = std::ptr::read(p.add(i)) {
                let (mut s, mut len) = (windows::core::PWSTR::null(), 0);
                let name = if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut s, &mut len).is_ok() {
                    let t = s.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(s.0.cast()));
                    t
                } else {
                    "encodeur matériel".into()
                };
                list.push((name, a));
            }
        }
        CoTaskMemFree(Some(p.cast()));
    }
    Ok(list)
}

impl Encoder {
    /// Essaie chaque carte graphique : toutes n'ont pas d'encodeur.
    pub fn open(size: (u32, u32), fps: u32, bitrate: u32) -> anyhow::Result<Self> {
        // SAFETY: initialisation standard, sans effet si elle a déjà eu lieu.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut why = String::from("aucune carte graphique");
        for i in 0.. {
            // SAFETY: l'énumération s'arrête à la première erreur.
            let Ok(a) = (unsafe { factory.EnumAdapters1(i) }) else { break };
            let luid = unsafe { a.GetDesc1()? }.AdapterLuid;
            for (name, activate) in hardware_on(luid).unwrap_or_default() {
                match Self::build(&a, &activate, name.clone(), size, fps, bitrate) {
                    Ok(e) => return Ok(e),
                    Err(e) => why = format!("{name} : {e:#}"),
                }
            }
        }
        bail!("Aucun encodeur vidéo matériel utilisable ({why}).")
    }

    fn build(adapter: &IDXGIAdapter1, activate: &IMFActivate, name: String, size: (u32, u32), fps: u32, bitrate: u32) -> anyhow::Result<Self> {
        let (device, context) = device_on(adapter)?;
        // SAFETY: suite d'appels COM documentée ; chaque erreur interrompt la construction.
        unsafe {
            let mft: IMFTransform = activate.ActivateObject()?;
            let attrs = mft.GetAttributes()?;
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.context("gestionnaire")?;
            manager.ResetDevice(&device, token)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let codec: ICodecAPI = mft.cast()?;
            // Selon le pilote, certains réglages manquent : l'encodage reste possible.
            let set = |k: &GUID, v: VARIANT| codec.SetValue(k, &v).is_ok();
            set(&CODECAPI_AVEncCommonRateControlMode, number(RATE_MODE));
            set(&CODECAPI_AVLowLatencyMode, boolean(true));
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, number(0));
            set(&CODECAPI_AVEncMPVGOPSize, number(fps * 10));

            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            t.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, wide(size))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, wide((fps, 1)))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, wide((1, 1)))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
            mft.SetOutputType(0, &t, 0).context("sortie H.264")?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, wide(size))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, wide((fps, 1)))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &t, 0).context("entrée NV12")?;
            set(&CODECAPI_AVEncCommonMeanBitRate, number(bitrate));
            set(&CODECAPI_AVEncCommonMaxBitRate, number(bitrate));
            set(&CODECAPI_AVEncCommonBufferSize, number(bitrate / fps * 2));
            // Quatre tranches : le récepteur les décode sur ses deux cœurs à la fois.
            set(&CODECAPI_AVEncSliceControlMode, number(2));
            set(&CODECAPI_AVEncSliceControlSize, number(size.1.div_ceil(16).div_ceil(4)));

            let video: ID3D11VideoDevice = device.cast()?;
            let blit: ID3D11VideoContext = context.cast()?;
            let (enumerator, processor) = processor(&video, &blit, size, size, fps)?;
            let mut targets = vec![];
            for _ in 0..6 {
                let d = D3D11_TEXTURE2D_DESC {
                    Width: size.0, Height: size.1, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32, CPUAccessFlags: 0, MiscFlags: 0,
                };
                let (mut tex, mut view) = (None, None);
                device.CreateTexture2D(&d, None, Some(&mut tex))?;
                let tex = tex.context("texture")?;
                let v = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
                video.CreateVideoProcessorOutputView(&tex, &enumerator, &v, Some(&mut view))?;
                targets.push((tex, view.context("vue")?));
            }

            let (tx, events) = mpsc::channel();
            let generator = Shared((mft.cast::<IMFMediaEventGenerator>()?, mft.clone()));
            std::thread::Builder::new().name("encodeur".into()).spawn(move || {
                let g = generator;
                pump(&g.0.0, &g.0.1, &tx);
            })?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { device, context, video, blit, enumerator, processor, source: size, targets, next: 0, mft, codec, events, ready: 0, count: 0, times: VecDeque::new(), header: vec![], name, size, fps })
        }
    }

    pub fn force_key(&self) {
        // SAFETY: réglage dynamique documenté ; un refus laisse l'encodeur inchangé.
        let _ = unsafe { self.codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &number(1)) };
    }
    pub fn bitrate(&self, bits: u32) {
        // SAFETY: idem.
        unsafe {
            let _ = self.codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &number(bits));
            let _ = self.codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &number(bits));
            let _ = self.codec.SetValue(&CODECAPI_AVEncCommonBufferSize, &number(bits / self.fps * 2));
        }
    }

    /// Convertit et met à l'échelle sur la carte graphique, puis confie l'image à l'encodeur.
    pub fn encode(&mut self, source: &ID3D11Texture2D, at: Option<f64>) -> anyhow::Result<()> {
        // SAFETY: vues et textures vivent jusqu'à la fin des appels ; l'encodeur retient la sienne.
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut d);
            if self.source != (d.Width, d.Height) {
                (self.enumerator, self.processor) = processor(&self.video, &self.blit, (d.Width, d.Height), self.size, self.fps)?;
                self.source = (d.Width, d.Height);
            }
            let v = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut view = None;
            self.video.CreateVideoProcessorInputView(source, &self.enumerator, &v, Some(&mut view))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(view), ..Default::default() };
            let (texture, out) = &self.targets[self.next];
            let r = self.blit.VideoProcessorBlt(&self.processor, out, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r?;
            self.context.Flush();
            self.next = (self.next + 1) % self.targets.len();

            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let step = 10_000_000 / i64::from(self.fps);
            sample.SetSampleTime(self.count * step)?;
            sample.SetSampleDuration(step)?;
            self.mft.ProcessInput(0, &sample, 0)?;
        }
        self.count += 1;
        self.times.push_back(at);
        self.ready -= 1;
        Ok(())
    }

    fn handle(&mut self, e: Event, out: &mut Vec<Encoded>) -> anyhow::Result<()> {
        match e {
            Event::NeedInput => self.ready += 1,
            Event::Output(mut f) => {
                f.at = self.times.pop_front().flatten();
                // Certains pilotes n'écrivent les en-têtes qu'une fois : un récepteur qui se
                // resynchronise en a besoin à chaque image complète.
                if let Some(h) = headers(&f.data) {
                    self.header = h.to_vec();
                } else if f.key {
                    f.data.splice(0..0, self.header.iter().copied());
                }
                out.push(f);
            }
            Event::Failed(e) => bail!("L'encodeur s'est arrêté : {e}"),
        }
        Ok(())
    }

    /// Images encodées disponibles. Attend au plus `wait` qu'il se passe quelque chose.
    pub fn poll(&mut self, wait: Duration) -> anyhow::Result<Vec<Encoded>> {
        let mut out = vec![];
        if let Ok(e) = self.events.recv_timeout(wait) {
            self.handle(e, &mut out)?;
        }
        while let Ok(e) = self.events.try_recv() {
            self.handle(e, &mut out)?;
        }
        Ok(out)
    }
    pub fn can_encode(&self) -> bool {
        self.ready > 0
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: arrêt documenté ; il débloque aussi le fil des événements.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}

fn processor(video: &ID3D11VideoDevice, blit: &ID3D11VideoContext, from: (u32, u32), to: (u32, u32), fps: u32) -> windows::core::Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)> {
    let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
    let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, InputFrameRate: rate, InputWidth: from.0, InputHeight: from.1,
        OutputFrameRate: rate, OutputWidth: to.0, OutputHeight: to.1, Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };
    // SAFETY: création d'objets D3D11 avec des descriptions complètes.
    unsafe {
        let e = video.CreateVideoProcessorEnumerator(&d)?;
        let p = video.CreateVideoProcessor(&e, 0)?;
        // Le plan vidéo du récepteur attend du BT.601 en plage réduite.
        let b: ID3D11VideoContext1 = blit.cast()?;
        b.VideoProcessorSetStreamColorSpace1(&p, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        b.VideoProcessorSetOutputColorSpace1(&p, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601);
        blit.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false);
        let (w, h) = fit(from, to);
        let (x, y) = ((to.0 - w) / 2, (to.1 - h) / 2);
        let r = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
        blit.VideoProcessorSetStreamDestRect(&p, 0, true, Some(&r));
        Ok((e, p))
    }
}

/// Plus grande taille aux proportions de `from` qui tient dans `to`, en nombres pairs.
fn fit(from: (u32, u32), to: (u32, u32)) -> (u32, u32) {
    let (w, h) = if from.0 * to.1 > to.0 * from.1 { (to.0, to.0 * from.1 / from.0) } else { (to.1 * from.0 / from.1, to.1) };
    (w & !1, h & !1)
}

/// Blocs SPS et PPS placés en tête d'une image, s'ils y sont.
fn headers(d: &[u8]) -> Option<&[u8]> {
    let starts: Vec<usize> = d.windows(3).take(400).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    let kind = |i: usize| d.get(i + 3).map_or(0, |b| b & 31);
    let first = starts.iter().position(|&i| kind(i) == 7)?;
    let end = starts[first..].iter().copied().find(|&i| !matches!(kind(i), 7 | 8))?;
    let from = starts[first] - usize::from(starts[first] > 0 && d[starts[first] - 1] == 0);
    Some(&d[from..end - usize::from(d[end - 1] == 0)])
}

#[allow(non_upper_case_globals)] // noms de Windows
fn pump(events: &IMFMediaEventGenerator, mft: &IMFTransform, tx: &mpsc::Sender<Event>) {
    loop {
        // SAFETY: attente bloquante ; l'arrêt de l'encodeur la termine par une erreur.
        let kind = unsafe { events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)).and_then(|e| e.GetType()) };
        let e = match kind.map(|k| MF_EVENT_TYPE(k as i32)) {
            Ok(METransformNeedInput) => Event::NeedInput,
            Ok(METransformHaveOutput) => match output(mft) {
                Ok(Some(f)) => Event::Output(f),
                Ok(None) => continue,
                Err(e) => Event::Failed(e.message()),
            },
            Ok(MEError) => Event::Failed("erreur du pilote".into()),
            Ok(_) => continue,
            Err(_) => return,
        };
        if tx.send(e).is_err() {
            return;
        }
    }
}

fn output(mft: &IMFTransform) -> windows::core::Result<Option<Encoded>> {
    // SAFETY: un encodeur matériel fournit lui-même l'échantillon ; on le libère après copie.
    unsafe {
        let mut b = [MFT_OUTPUT_DATA_BUFFER::default()];
        let mut status = 0;
        let r = mft.ProcessOutput(0, &mut b, &mut status);
        let sample = ManuallyDrop::take(&mut b[0].pSample);
        drop(ManuallyDrop::take(&mut b[0].pEvents));
        if let Err(e) = r {
            if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                let t = mft.GetOutputAvailableType(0, 0)?;
                mft.SetOutputType(0, &t, 0)?;
                return Ok(None);
            }
            return Err(e);
        }
        let Some(s) = sample else { return Ok(None) };
        let key = s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1;
        let buffer = s.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut p, None, Some(&mut n))?;
        let data = std::slice::from_raw_parts(p, n as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some(Encoded { data, key, at: None }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_headers_and_keeps_the_shape() {
        let d = [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(headers(&d), Some(&d[6..19]));
        assert_eq!(headers(&[0, 0, 0, 1, 0x41, 5, 5]), None);
        assert_eq!(fit((1920, 1080), (1280, 720)), (1280, 720));
        assert_eq!(fit((1280, 1024), (1920, 1080)), (1350, 1080));
        assert_eq!(fit((3440, 1440), (1920, 1080)), (1920, 802));
    }
}
