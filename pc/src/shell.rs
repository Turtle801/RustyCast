//! Ce qui touche au bureau Windows : instance unique, fenêtre cachée, démarrage automatique.
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow, IsIconic};
use windows::core::{PCWSTR, w};

pub const TITLE: &str = "RustyCast";
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Faux si RustyCast tourne déjà : sa fenêtre est alors ramenée devant.
pub fn only_one() -> bool {
    // SAFETY: le mutex nommé reste ouvert, volontairement, jusqu'à la fin du programme.
    let taken = unsafe { CreateMutexW(None, false, w!("Local\\RustyCastPC")).is_ok() && GetLastError() == ERROR_ALREADY_EXISTS };
    if taken {
        show();
    }
    !taken
}

fn window() -> Option<HWND> {
    // SAFETY: recherche par titre exact.
    unsafe { FindWindowW(None, w!("RustyCast")).ok() }
}

pub fn show() {
    if let Some(h) = window() {
        // SAFETY: une fenêtre fermée entre-temps rend seulement une erreur.
        unsafe {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn hide() {
    if let Some(h) = window() {
        // SAFETY: idem.
        unsafe { let _ = ShowWindow(h, SW_HIDE); }
    }
}

pub fn starts_with_windows() -> bool {
    // SAFETY: simple test d'existence, sans tampon.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("RustyCast"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn set_start_with_windows(on: bool) -> anyhow::Result<()> {
    // SAFETY: la chaîne est terminée par un zéro et sa taille en octets est exacte.
    unsafe {
        if on {
            let cmd: Vec<u16> = format!("\"{}\" --cache\0", std::env::current_exe()?.display()).encode_utf16().collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("RustyCast"), REG_SZ.0, Some(cmd.as_ptr().cast()), (cmd.len() * 2) as u32).ok()?;
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("RustyCast")).ok()?;
        }
    }
    Ok(())
}
