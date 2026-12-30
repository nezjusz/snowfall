//! Run on startup: a per-user entry under the registry's Run key, which is the only record of it.

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// installer.iss removes this value on uninstall, so keep the name in step.
const NAME: PCWSTR = w!("Snowfall");

/// Quoted, since the path may contain spaces.
fn command() -> Result<HSTRING> {
    let mut quoted = std::ffi::OsString::from("\"");
    quoted.push(std::env::current_exe()?);
    quoted.push("\"");
    Ok(HSTRING::from(quoted))
}

/// False when the entry starts a different copy, so ticking the box again repairs it.
pub fn enabled() -> bool {
    let Ok(ours) = command() else { return false };
    let mut buf = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut size),
        )
    };
    // The size is in bytes and includes the closing zero.
    read.is_ok() && buf[..(size as usize / 2).saturating_sub(1)] == *ours.as_wide()
}

pub fn set(on: bool) -> Result<()> {
    unsafe {
        if on {
            let command = command()?;
            let size = (command.len() + 1) * 2;
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(command.as_ptr() as _),
                size as u32,
            )
            .ok()
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME).ok()
        }
    }
}
