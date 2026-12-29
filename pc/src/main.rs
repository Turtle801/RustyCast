//! RustyCast pour Windows : diffuse un écran sur le récepteur et sert les mises à jour du téléphone.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod audio;
mod capture;
mod encoder;
mod find;
mod net;
mod server;
mod settings;
mod shell;
mod speaker;
mod stream;

use eframe::egui;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // SAFETY: réglages du processus, faits avant d'ouvrir une fenêtre.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::Media::timeBeginPeriod(1);
    }
    if args.first().is_some_and(|a| a == "--mesure") {
        return measure(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "--son") {
        return hear(&args[1..]);
    }
    if !cfg!(feature = "apercu") && !shell::only_one() {
        return Ok(());
    }
    let hidden = args.iter().any(|a| a == "--cache");
    let icon = egui::IconData { rgba: include_bytes!("../assets/icone-32.rgba").to_vec(), width: 32, height: 32 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(shell::TITLE).with_inner_size([440.0, 940.0]).with_min_inner_size([360.0, 480.0]).with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(shell::TITLE, options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, hidden))))).map_err(|e| anyhow::anyhow!("{e}"))
}

/// `--son <ip:port> <secondes>`, jeton dans `RUSTYCAST_JETON` : joue ici le son du récepteur.
fn hear(a: &[String]) -> anyhow::Result<()> {
    let [to, secs] = a else { anyhow::bail!("arguments manquants") };
    let s = speaker::Speaker::start(to.parse()?, std::env::var("RUSTYCAST_JETON")?, "Mesure".into(), Default::default());
    for _ in 0..secs.parse::<u32>()? {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if let Some(e) = s.ended() {
            println!("fin : {e}");
            break;
        }
        let t = s.stats();
        println!("joué {:.1} s, écart {:.1} ms, sauts {}", t.played as f64 / 48_000.0, t.error_ms, t.jumps);
    }
    Ok(())
}

/// `--mesure <ip:port> <écran> <l> <h> <i/s> <secondes>`, jeton dans `RUSTYCAST_JETON` : écrit
/// les chiffres d'une diffusion, sans fenêtre.
fn measure(a: &[String]) -> anyhow::Result<()> {
    let [to, screen, w, h, fps, secs] = a else { anyhow::bail!("arguments manquants") };
    let screens = capture::monitors();
    let screen = screens.get(screen.parse::<usize>()?).ok_or_else(|| anyhow::anyhow!("écran inconnu"))?;
    let s = stream::Session::start(to.parse()?, &std::env::var("RUSTYCAST_JETON")?, "Mesure", screen, true, ((w.parse()?, h.parse()?), fps.parse()?, 8_000_000))?;
    println!("{}, {}", screen.label, s.encoder);
    for _ in 0..secs.parse::<u32>()? {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if let Some(e) = s.ended() {
            println!("fin : {e:?}");
            break;
        }
        let t = s.stats();
        println!("retard {:.0} ms (pire {:.0}), {:.0} i/s, {:.1} Mbit/s, encodage {:.1} ms, pertes {}, sautées {}",
            t.latency_ms.unwrap_or(-1.0), t.worst_ms, t.fps, t.mbps, t.encode_ms, t.lost, t.skipped);
    }
    Ok(())
}
