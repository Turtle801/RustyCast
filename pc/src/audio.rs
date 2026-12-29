//! Son joué par le PC, tel quel : le compresser ajouterait du retard pour rien.
use rustycast_common::packet::AUDIO_BYTES;
use windows::Win32::Media::Audio::*;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_READ};
use windows::core::GUID;

pub const OUTPUT: &str = "RustyCast Output Audio";
fn priority(name:&str,driver:&str)->u8 {
    if name.eq_ignore_ascii_case(OUTPUT) || name.to_ascii_lowercase().starts_with("rustycast output audio (") { 2 }
    else if name.eq_ignore_ascii_case("CABLE Input (VB-Audio Virtual Cable)") ||
        (driver.eq_ignore_ascii_case(VIRTUAL_DRIVER) && name.eq_ignore_ascii_case("CABLE Input")) { 1 } else { 0 }
}
#[test]
fn dedicated_output_wins(){
    assert_eq!(priority("RustyCast Output Audio (VB-Audio Virtual Cable)", "VB-Audio Virtual Cable"),2);
    assert_eq!(priority(OUTPUT,""),2);
    assert_eq!(priority("Haut-parleurs (Epson Projection Audio)","Epson Projection Audio"),0);
    assert_eq!(priority("CABLE In 16 Ch (VB-Audio Virtual Cable)",VIRTUAL_DRIVER),0);
    assert_eq!(priority("CABLE Input","VB-Audio Virtual Cable"),1);
    assert_eq!(priority("CABLE Input (VB-Audio Virtual Cable)",""),1);
}
const VIRTUAL_DRIVER: &str = "VB-Audio Virtual Cable";
const DRIVER_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822), pid: 2 };
const FULL_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outputs {
    /// Nom de la sortie réservée au projecteur, si ce PC en a une.
    pub cast: Option<String>,
    /// Sortie choisie dans Windows.
    pub current: String,
    pub to_cast: bool,
}

/// État des sorties de Windows. COM doit être initialisé sur ce fil.
pub fn outputs() -> windows::core::Result<Outputs> {
    // SAFETY: simples lectures par COM.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let cast = virtual_output(&devices)?;
        let current = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let to_cast = if let Some(target)=&cast { endpoint_id(target)? == endpoint_id(&current)? } else { false };
        Ok(Outputs { cast: cast.map(|d| property(&d, &FULL_NAME)).transpose()?, current: property(&current, &FULL_NAME)?, to_cast })
    }
}

fn endpoint_id(d:&IMMDevice)->windows::core::Result<windows::core::HSTRING>{
    unsafe {
        let ptr=d.GetId()?;
        let value=ptr.to_hstring();
        windows::Win32::System::Com::CoTaskMemFree(Some(ptr.0.cast()));
        Ok(value)
    }
}

fn virtual_output(devices: &IMMDeviceEnumerator) -> windows::core::Result<Option<IMMDevice>> {
    // SAFETY: simples lectures par COM.
    unsafe {
        let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut fallback=None;
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            match priority(&property(&d,&FULL_NAME).unwrap_or_default(),&property(&d,&DRIVER_NAME).unwrap_or_default()) {
                2=>return Ok(Some(d)),
                1=>fallback=Some(d),
                _=>{}
            }
        }
        Ok(fallback)
    }
}

fn property(d: &IMMDevice, key: &PROPERTYKEY) -> windows::core::Result<String> {
    // SAFETY: lecture d'une propriété, libérée par son type.
    unsafe { Ok(d.OpenPropertyStore(STGM_READ)?.GetValue(key)?.to_string()) }
}

/// La sortie réservée au projecteur si elle existe, sinon celle que Windows utilise.
fn source(devices: &IMMDeviceEnumerator) -> windows::core::Result<IMMDevice> {
    // SAFETY: simple lecture par COM.
    virtual_output(devices)?.map_or_else(|| unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) }, Ok)
}

/// Appelle `send` par blocs de 5 ms jusqu'à ce que `stop` réponde oui. Suit les changements de
/// sortie audio en rouvrant la capture.
pub fn run(stop: impl Fn() -> bool, mut send: impl FnMut(&[u8])) {
    // SAFETY: initialisation de COM pour ce fil.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    while !stop() {
        if let Err(e) = capture(&stop, &mut send) {
            eprintln!("son : {}", e.message());
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}

fn capture(stop: &impl Fn() -> bool, send: &mut impl FnMut(&[u8])) -> windows::core::Result<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000,
        nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0,
    };
    // SAFETY: suite d'appels WASAPI documentée ; chaque tampon obtenu est rendu avant le suivant.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = source(&devices)?;
        let id = endpoint_id(&device)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)?;
        let input: IAudioCaptureClient = client.GetService()?;
        // Un lecteur ouvert mais muet : sinon une sortie inutilisée s'arrête et raterait le début des sons.
        let awake: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        awake.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &format, None)?;
        awake.Start()?;
        client.Start()?;
        let mut pending: Vec<u8> = vec![];
        let mut turns = 0u32;
        while !stop() {
            std::thread::sleep(std::time::Duration::from_millis(3));
            while input.GetNextPacketSize()? > 0 {
                let (mut p, mut frames, mut status) = (std::ptr::null_mut(), 0, 0);
                input.GetBuffer(&mut p, &mut frames, &mut status, None, None)?;
                let n = frames as usize * 4;
                if status & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    pending.resize(pending.len() + n, 0);
                } else {
                    pending.extend_from_slice(std::slice::from_raw_parts(p, n));
                }
                input.ReleaseBuffer(frames)?;
            }
            let whole = pending.len() / AUDIO_BYTES * AUDIO_BYTES;
            pending[..whole].chunks(AUDIO_BYTES).for_each(&mut *send);
            pending.drain(..whole);
            turns += 1;
            if turns.is_multiple_of(300) && endpoint_id(&source(&devices)?)? != id {
                break;
            }
        }
        awake.Stop()?;
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Sans bruit : la sortie virtuelle n'a pas de haut-parleur.
    #[test]
    #[ignore = "demande la sortie virtuelle RustyCast ou VB-CABLE"]
    fn sound_sent_to_the_virtual_output_is_captured() {
        let t = Instant::now();
        let player = std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let device = virtual_output(&devices).unwrap().expect("sortie virtuelle absente");
            println!("{:?}", outputs().unwrap());
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000,
                nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0,
            };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &format, None).unwrap();
            let sink: IAudioRenderClient = client.GetService().unwrap();
            client.Start().unwrap();
            let (mut n, mut began) = (0u32, None);
            while t.elapsed() < Duration::from_secs(4) {
                let room = 4800u32.min(client.GetBufferSize().unwrap()) - client.GetCurrentPadding().unwrap().min(4800);
                let p = sink.GetBuffer(room).unwrap().cast::<i16>();
                // Silence pendant 2 s, puis un la.
                let on = t.elapsed() > Duration::from_secs(2);
                if on && began.is_none() {
                    began = Some(t.elapsed().as_secs_f64() * 1000.0 + f64::from(client.GetCurrentPadding().unwrap()) / 48.0);
                }
                for i in 0..room * 2 {
                    let v = if on { (f64::from((n + i) / 2) * 440.0 / 48_000.0 * std::f64::consts::TAU).sin() * 8000.0 } else { 0.0 };
                    p.add(i as usize).write(v as i16);
                }
                n += room * 2;
                sink.ReleaseBuffer(room, 0).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            began.unwrap()
        });
        let (mut heard, mut loud, mut total) = (None, 0, 0);
        run(|| t.elapsed() > Duration::from_millis(3800), |d| {
            let peak = d.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max().unwrap();
            if t.elapsed() > Duration::from_secs(2) {
                total += 1;
            }
            if peak > 1000 {
                heard.get_or_insert(t.elapsed().as_secs_f64() * 1000.0);
                loud += 1;
            }
        });
        let sent = player.join().unwrap();
        println!("retard {:.0} ms, {loud} blocs sonores sur {total}", heard.expect("rien entendu") - sent);
        assert!(loud > 250);
    }
}
