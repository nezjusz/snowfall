//! Snowfall: snow over your desktop. This file has the tray icon and settings window.
#![windows_subsystem = "windows"]

mod gpu;
mod overlay;
mod settings;
mod sim;
mod startup;

use settings::{SETTINGS, SLIDERS};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::OnceLock;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ApplicationInstallationAndServicing::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_SETTINGS: u32 = WM_APP + 2;
const ID_SLIDER: i32 = 100;
const ID_VALUE: i32 = 200;
const ID_SAVER: i32 = 300;
const ID_PAUSE: i32 = 301;
const ID_QUIT: i32 = 302;
const ID_SETTINGS: i32 = 303;
const ID_STARTUP: i32 = 304;
const ID_RESET: i32 = 305;
const TBM_GETPOS: u32 = WM_USER;

/// Event handle that wakes the render thread.
static WAKE: OnceLock<isize> = OnceLock::new();
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn wake() {
    if let Some(h) = WAKE.get() {
        unsafe {
            let _ = SetEvent(HANDLE(*h as _));
        }
    }
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).unwrap_or_default().into() }
}

/// A 32x32 six-armed snowflake, drawn in code so there is no image file to ship.
fn icon() -> HICON {
    let mut px = [0u8; 32 * 32 * 4];
    for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i % 32) as f32 - 15.5, (i / 32) as f32 - 15.5);
        let mut d = f32::MAX;
        for arm in 0..6 {
            let (s, c) = (arm as f32 * std::f32::consts::FRAC_PI_3).sin_cos();
            let (along, side) = (y * c + x * s, (x * c - y * s).abs());
            if (0.0..=14.5).contains(&along) {
                d = d.min(side);
                // Little branches near the tip.
                if along > 7.0 && side < 5.0 {
                    d = d.min((along - 8.0 - side).abs() * 0.7);
                }
            }
        }
        let a = (2.1 - d).clamp(0.0, 1.0);
        p.copy_from_slice(&[255, 205, 120, (a * 255.0) as u8]);
    }
    let mask = [0u8; 32 * 4];
    unsafe { CreateIcon(instance(), 32, 32, 1, 32, mask.as_ptr(), px.as_ptr()).unwrap_or_default() }
}

fn tray(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: HICON(GetClassLongPtrW(hwnd, GCLP_HICON) as _),
            ..Default::default()
        };
        for (to, from) in d.szTip.iter_mut().zip("Snowfall".encode_utf16()) {
            *to = from;
        }
        let _ = Shell_NotifyIconW(action, &d);
    }
}

/// Shown once per run, since Windows may tuck new tray icons behind the ^ arrow.
fn say_still_running(hwnd: HWND) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Relaxed) {
        return;
    }
    let mut d = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO | NIIF_NOSOUND,
        ..Default::default()
    };
    for (to, from) in d.szInfoTitle.iter_mut().zip("Still snowing".encode_utf16()) {
        *to = from;
    }
    let text = "Click the snowflake icon near the clock for settings. Right-click it to quit.";
    for (to, from) in d.szInfo.iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

fn tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let checked = if SETTINGS.paused.load(Relaxed) {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS as usize, w!("Settings"));
        let _ = AppendMenuW(menu, MF_STRING | checked, ID_PAUSE as usize, w!("Pause"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT as usize, w!("Quit"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

fn show_settings(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn show_value(hwnd: HWND, i: usize) {
    let text = HSTRING::from(format!("{}%", SLIDERS[i].value.load(Relaxed)));
    unsafe {
        let _ = SetDlgItemTextW(hwnd, ID_VALUE + i as i32, &text);
    }
}

/// Moves the sliders and the power saver box to match SETTINGS.
fn show_values(hwnd: HWND) {
    for (i, s) in SLIDERS.iter().enumerate() {
        let position = LPARAM(s.value.load(Relaxed) as isize);
        unsafe {
            SendDlgItemMessageW(hwnd, ID_SLIDER + i as i32, TBM_SETPOS, WPARAM(1), position);
        }
        show_value(hwnd, i);
    }
    let saver = DLG_BUTTON_CHECK_STATE(SETTINGS.saver.load(Relaxed) as u32);
    unsafe {
        let _ = CheckDlgButton(hwnd, ID_SAVER, saver);
    }
}

fn create_controls(hwnd: HWND) -> Result<()> {
    unsafe {
        let dpi = GetDpiForWindow(hwnd) as i32;
        let px = |v: i32| v * dpi / 96;
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as _),
            0,
            dpi as u32,
        )?;
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let add = |class: PCWSTR, text: PCWSTR, style: u32, r: [i32; 4], id: i32| -> Result<HWND> {
            let c = CreateWindowExW(
                Default::default(),
                class,
                text,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(r[0]),
                px(r[1]),
                px(r[2]),
                px(r[3]),
                hwnd,
                HMENU(id as usize as _),
                instance(),
                None,
            )?;
            SendMessageW(c, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            Ok(c)
        };
        let tab = WS_TABSTOP.0;
        for (i, s) in SLIDERS.iter().enumerate() {
            let y = 18 + 40 * i as i32;
            let label = HSTRING::from(s.label);
            add(
                w!("STATIC"),
                PCWSTR(label.as_ptr()),
                0,
                [18, y + 4, 80, 20],
                0,
            )?;
            let t = add(
                TRACKBAR_CLASSW,
                PCWSTR::null(),
                TBS_NOTICKS | tab,
                [98, y, 210, 30],
                ID_SLIDER + i as i32,
            )?;
            SendMessageW(t, TBM_SETRANGEMIN, WPARAM(0), LPARAM(s.min as isize));
            SendMessageW(t, TBM_SETRANGEMAX, WPARAM(0), LPARAM(s.max as isize));
            add(
                w!("STATIC"),
                PCWSTR::null(),
                2,
                [308, y + 4, 48, 20],
                ID_VALUE + i as i32,
            )?;
        }
        let check = BS_AUTOCHECKBOX as u32 | tab;
        add(
            w!("BUTTON"),
            w!("Power saver (30 frames per second)"),
            check,
            [18, 182, 300, 22],
            ID_SAVER,
        )?;
        add(
            w!("BUTTON"),
            w!("Pause snow"),
            check,
            [18, 210, 300, 22],
            ID_PAUSE,
        )?;
        add(
            w!("BUTTON"),
            w!("Run on startup"),
            check,
            [18, 238, 300, 22],
            ID_STARTUP,
        )?;
        add(
            w!("BUTTON"),
            w!("Reset to defaults"),
            tab,
            [18, 272, 130, 28],
            ID_RESET,
        )?;
        add(
            w!("BUTTON"),
            w!("Quit Snowfall"),
            tab,
            [246, 272, 110, 28],
            ID_QUIT,
        )?;
        add(
            w!("STATIC"),
            w!("X hides this in the system tray."),
            0,
            [18, 310, 338, 20],
            0,
        )?;
        show_values(hwnd);
        let _ = CheckDlgButton(
            hwnd,
            ID_STARTUP,
            DLG_BUTTON_CHECK_STATE(startup::enabled() as u32),
        );
    }
    Ok(())
}

extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                if create_controls(hwnd).is_err() {
                    return LRESULT(-1);
                }
                tray(hwnd, NIM_ADD);
            }
            WM_HSCROLL => {
                let id = GetDlgCtrlID(HWND(lp.0 as _)) - ID_SLIDER;
                if let Some(s) = SLIDERS.get(id as usize) {
                    let v =
                        SendMessageW(HWND(lp.0 as _), TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32;
                    s.value.store(v, Relaxed);
                    show_value(hwnd, id as usize);
                    wake();
                }
            }
            WM_COMMAND => match (wp.0 & 0xffff) as i32 {
                ID_SETTINGS => show_settings(hwnd),
                ID_SAVER => {
                    SETTINGS.saver.fetch_xor(true, Relaxed);
                    wake();
                }
                ID_PAUSE => {
                    let on = !SETTINGS.paused.fetch_xor(true, Relaxed);
                    let _ = CheckDlgButton(hwnd, ID_PAUSE, DLG_BUTTON_CHECK_STATE(on as u32));
                    wake();
                }
                ID_RESET => {
                    settings::reset();
                    show_values(hwnd);
                    wake();
                }
                ID_STARTUP => {
                    let on = IsDlgButtonChecked(hwnd, ID_STARTUP) != 0;
                    if let Err(e) = startup::set(on) {
                        let text =
                            HSTRING::from(format!("Could not change run on startup.\n\n{e}"));
                        MessageBoxW(hwnd, &text, w!("Snowfall"), MB_ICONERROR);
                    }
                    let on = startup::enabled() as u32;
                    let _ = CheckDlgButton(hwnd, ID_STARTUP, DLG_BUTTON_CHECK_STATE(on));
                }
                ID_QUIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            },
            WM_TRAY => match lp.0 as u32 {
                WM_LBUTTONUP => show_settings(hwnd),
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            },
            WM_SHOW_SETTINGS => show_settings(hwnd),
            WM_CLOSE => {
                settings::save();
                let _ = ShowWindow(hwnd, SW_HIDE);
                say_still_running(hwnd);
            }
            WM_ENDSESSION if wp.0 != 0 => settings::save(),
            WM_DESTROY => {
                settings::save();
                tray(hwnd, NIM_DELETE);
                PostQuitMessage(0);
            }
            // Explorer restarted, so the icon has to be added again.
            m if m == TASKBAR_CREATED.load(Relaxed) && m != 0 => tray(hwnd, NIM_ADD),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

/// Modern-looking controls without embedding a manifest: borrow the one inside shell32.dll.
unsafe fn enable_visual_styles() {
    let mut dir = [0u16; 260];
    let n = GetSystemDirectoryW(Some(&mut dir)) as usize;
    let dir = HSTRING::from_wide(&dir[..n]).unwrap_or_default();
    let ctx = ACTCTXW {
        cbSize: std::mem::size_of::<ACTCTXW>() as u32,
        dwFlags: 0x8 | 0x4, // resource name and assembly directory are set
        lpSource: w!("shell32.dll"),
        lpAssemblyDirectory: PCWSTR(dir.as_ptr()),
        lpResourceName: PCWSTR(124 as _),
        ..Default::default()
    };
    if let Ok(h) = CreateActCtxW(&ctx) {
        let mut cookie = 0;
        let _ = ActivateActCtx(h, &mut cookie);
    }
    let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_BAR_CLASSES,
    });
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Starting it again just opens the settings of the copy that is already running.
        let _mutex = CreateMutexW(None, false, w!("Local\\SnowfallSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(w!("SnowfallSettings"), None) {
                let _ = SetForegroundWindow(h);
                let _ = PostMessageW(h, WM_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        enable_visual_styles();
        let returning = settings::load();
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);

        let event = CreateEventW(None, false, false, None)?;
        let _ = WAKE.set(event.0 as isize);
        let stats = std::env::args().any(|a| a == "--stats");

        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(settings_proc),
            hInstance: instance(),
            hIcon: icon(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as _),
            lpszClassName: w!("SnowfallSettings"),
            ..Default::default()
        });
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let dpi = GetDpiForSystem();
        let mut r = RECT {
            right: 374 * dpi as i32 / 96,
            bottom: 340 * dpi as i32 / 96,
            ..Default::default()
        };
        AdjustWindowRectExForDpi(&mut r, style, false, Default::default(), dpi)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let hwnd = CreateWindowExW(
            Default::default(),
            w!("SnowfallSettings"),
            w!("Snowfall"),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - h) / 2,
            w,
            h,
            None,
            None,
            instance(),
            None,
        )?;
        if !returning {
            show_settings(hwnd);
        }

        let owner = hwnd.0 as isize;
        let renderer = std::thread::spawn(move || {
            let event = HANDLE(*WAKE.get().unwrap() as _);
            if let Err(e) = overlay::run(event, stats) {
                let text = HSTRING::from(format!("Snowfall could not draw on this PC.\n\n{e}"));
                MessageBoxW(None, &text, w!("Snowfall"), MB_ICONERROR);
                let _ = PostMessageW(
                    HWND(owner as _),
                    WM_COMMAND,
                    WPARAM(ID_QUIT as usize),
                    LPARAM(0),
                );
            }
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        SETTINGS.quit.store(true, Relaxed);
        wake();
        let _ = renderer.join();
    }
    Ok(())
}
