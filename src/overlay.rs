//! The render thread: one click-through, always-on-top window per monitor.

use crate::gpu::{Gpu, Surface};
use crate::settings::SETTINGS;
use crate::sim::{Mouse, Params, Sim, Win};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static DISPLAY_CHANGED: AtomicBool = AtomicBool::new(false);

struct Overlay {
    // Declared before the window handle's Drop runs, so the GPU side lets go first.
    surface: Option<Surface>,
    hwnd: HWND,
    bounds: RECT,
    scale: f32,
    monitor: HMONITOR,
    sim: Sim,
    cleared: bool,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.surface = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            DISPLAY_CHANGED.store(true, Relaxed);
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn monitors() -> Vec<HMONITOR> {
    extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(m) };
        TRUE
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

fn info(m: HMONITOR) -> MONITORINFO {
    let mut i = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetMonitorInfoW(m, &mut i);
    }
    i
}

impl Overlay {
    fn new(gpu: &Gpu, monitor: HMONITOR, seed: u32) -> Result<Overlay> {
        let r = info(monitor).rcMonitor;
        // One pixel short, otherwise Windows takes us for a full-screen app and mutes notifications.
        let (w, h) = (r.right - r.left, r.bottom - r.top - 1);
        let (mut dpi, mut dpi_y) = (96, 96);
        unsafe {
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOREDIRECTIONBITMAP,
                w!("SnowfallOverlay"),
                w!("Snowfall overlay"),
                WS_POPUP,
                r.left,
                r.top,
                w,
                h,
                None,
                None,
                GetModuleHandleW(None)?,
                None,
            )?;
            let mut o = Overlay {
                surface: None,
                hwnd,
                bounds: r,
                scale: dpi as f32 / 96.0,
                monitor,
                sim: Sim::new(w as f32, h as f32, dpi as f32 / 96.0, seed),
                cleared: false,
            };
            o.surface =
                Some(gpu.surface(hwnd, w as u32, h as u32, o.sim.piles[0].heights.len())?);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(o)
        }
    }

    /// Stay on top, and rest the pile on the taskbar unless a full-screen window covers it.
    fn housekeeping(&mut self, raise: bool) {
        let i = info(self.monitor);
        unsafe {
            if raise {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                );
            }
            let fg = GetForegroundWindow();
            let mut r = RECT::default();
            let mut class = [0u16; 32];
            let n = GetClassNameW(fg, &mut class) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            let full = GetWindowRect(fg, &mut r).is_ok()
                && r.left <= i.rcMonitor.left
                && r.top <= i.rcMonitor.top
                && r.right >= i.rcMonitor.right
                && r.bottom >= i.rcMonitor.bottom
                && !IsZoomed(fg).as_bool()
                && class != "Progman"
                && class != "WorkerW";
            let bottom = if full {
                i.rcMonitor.bottom
            } else {
                i.rcWork.bottom
            };
            let top = i.rcMonitor.top;
            self.sim
                .set_floor(((bottom - top) as f32).min((i.rcMonitor.bottom - top - 1) as f32));
            self.sim.ceiling = (i.rcWork.top - top) as f32 + 40.0 * self.scale;
        }
    }

    fn place_windows(&mut self, windows: &[(HWND, RECT)], local: &mut Vec<Win>) {
        let b = self.bounds;
        local.clear();
        local.extend(
            windows
                .iter()
                .filter(|(_, r)| {
                    r.left < b.right && r.right > b.left && r.top < b.bottom && r.bottom > b.top
                })
                .map(|(h, r)| Win {
                    id: h.0 as isize,
                    x: (r.left - b.left) as f32,
                    y: (r.top - b.top) as f32,
                    w: (r.right - r.left) as f32,
                    h: (r.bottom - r.top) as f32,
                }),
        );
        self.sim.set_windows(local);
    }
}

/// The window's visible frame, without its invisible resize border and shadow.
fn frame(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe {
        DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, 16).ok()?;
    }
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

/// Lists ordinary visible windows, front to back.
fn find_windows(list: &mut Vec<(HWND, RECT)>) {
    extern "system" fn add(h: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<(HWND, RECT)>);
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return TRUE;
            }
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0) != 0 {
                return TRUE;
            }
            // "Cloaked" windows are on another virtual desktop or suspended.
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let mut class = [0u16; 32];
            let n = GetClassNameW(h, &mut class) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            if cloaked == 0 && class != "Progman" && class != "WorkerW" {
                if let Some(r) = frame(h) {
                    list.push((h, r));
                }
            }
            TRUE
        }
    }
    list.clear();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(list as *mut _ as isize));
    }
}

/// True while snow would only waste power: PC locked, or an exclusive full-screen game.
fn nobody_can_see_it() -> bool {
    match unsafe { SHQueryUserNotificationState() } {
        Ok(s) => s == QUNS_NOT_PRESENT || s == QUNS_RUNNING_D3D_FULL_SCREEN,
        Err(_) => false,
    }
}

/// How many screen refreshes each frame lasts, to get near 60 (or 30) frames per second,
/// and the length of one refresh in seconds.
fn pacing(saver: bool) -> (u32, f32) {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    let hz = if ok.as_bool() && mode.dmDisplayFrequency > 1 {
        mode.dmDisplayFrequency as f32
    } else {
        60.0
    };
    let goal = if saver { 30.0 } else { 60.0 };
    ((hz / goal).round().clamp(1.0, 4.0) as u32, 1.0 / hz)
}

fn params() -> Params {
    let v = |a: &std::sync::atomic::AtomicI32| a.load(Relaxed) as f32 / 100.0;
    Params {
        intensity: v(&SETTINGS.intensity),
        speed: v(&SETTINGS.speed),
        melt: v(&SETTINGS.melt),
        wind: v(&SETTINGS.wind),
    }
}

fn build(gpu: &Gpu) -> Result<Vec<Overlay>> {
    monitors()
        .into_iter()
        .enumerate()
        .map(|(i, m)| Overlay::new(gpu, m, 0x9E37_79B9u32.wrapping_mul(i as u32 + 1)))
        .collect()
}

/// Runs until quit. `wake` is signalled whenever a setting changes.
pub fn run(wake: HANDLE, stats: bool) -> Result<()> {
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: w!("SnowfallOverlay"),
            ..Default::default()
        });
        let mut failures = 0;
        while !SETTINGS.quit.load(Relaxed) {
            // Driver updates and similar events lose the GPU device: start over, but not forever.
            match session(wake, stats) {
                Ok(()) => failures = 0,
                Err(e) if failures >= 5 => return Err(e),
                Err(_) => {
                    failures += 1;
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
        Ok(())
    }
}

/// Draws until quit, or until the displays change and everything must be rebuilt.
unsafe fn session(wake: HANDLE, stats: bool) -> Result<()> {
    DISPLAY_CHANGED.store(false, Relaxed);
    let gpu = Gpu::new()?;
    let mut overlays = build(&gpu)?;
    if overlays.is_empty() {
        std::thread::sleep(Duration::from_secs(1));
        return Ok(());
    }
    let mut last = Instant::now();
    let mut checked: Option<Instant> = None;
    let mut scanned: Option<Instant> = None;
    let mut foreground = HWND::default();
    let mut unseen = false;
    let mut hidden = false;
    let mut saver = SETTINGS.saver.load(Relaxed);
    let (mut vsync, mut refresh) = pacing(saver);
    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let mut windows = Vec::new();
    let mut local = Vec::new();
    let mut columns = Vec::new();
    let (mut frames, mut late, mut busy, mut stats_from) = (0u32, 0u32, Duration::ZERO, last);

    loop {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
        if SETTINGS.quit.load(Relaxed) || DISPLAY_CHANGED.load(Relaxed) {
            return Ok(());
        }

        let now = Instant::now();
        // Raising ourselves makes Windows recompose everything, so only do it when needed.
        let fg = GetForegroundWindow();
        let switched = fg != foreground;
        foreground = fg;
        if switched || checked.is_none_or(|t| now - t >= Duration::from_secs(1)) {
            checked = Some(now);
            unseen = nobody_can_see_it();
            if !hidden {
                overlays.iter_mut().for_each(|o| o.housekeeping(switched));
            }
        }
        let paused = SETTINGS.paused.load(Relaxed);
        if (paused || unseen) != hidden {
            hidden = !hidden;
            for o in &overlays {
                let _ = ShowWindow(o.hwnd, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
        if saver != SETTINGS.saver.load(Relaxed) {
            saver = !saver;
            (vsync, refresh) = pacing(saver);
        }

        let p = params();
        let idle = p.intensity <= 0.0 && overlays.iter().all(|o| o.cleared);
        if hidden || idle {
            // Nothing to draw: sleep. Only the "can anyone see it" case needs re-checking.
            let timeout = if unseen && !paused { 1000 } else { INFINITE };
            MsgWaitForMultipleObjectsEx(Some(&[wake]), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            last = Instant::now();
            let _ = GetCursorPos(&mut cursor);
            continue;
        }

        // Look for new windows a few times a second, but follow known ones every frame.
        if switched || scanned.is_none_or(|t| now - t >= Duration::from_millis(250)) {
            scanned = Some(now);
            find_windows(&mut windows);
        } else {
            windows.retain_mut(|(h, r)| {
                let now_at = if IsWindowVisible(*h).as_bool() && !IsIconic(*h).as_bool() {
                    frame(*h)
                } else {
                    None
                };
                now_at.map(|n| *r = n).is_some()
            });
        }

        // Whole refreshes, so motion is even although we never wake at the exact same moment.
        let refreshes = ((now - last).as_secs_f32() / refresh).round().max(1.0);
        let dt = refreshes * refresh;
        last = now;
        // Polling the position costs almost nothing, unlike a global mouse hook.
        let old = cursor;
        let have_mouse = GetCursorPos(&mut cursor).is_ok();
        for (i, o) in overlays.iter_mut().enumerate() {
            let r = o.bounds;
            let inside = have_mouse && PtInRect(&r, cursor).as_bool();
            let mouse = inside.then(|| Mouse {
                x: (cursor.x - r.left) as f32,
                y: (cursor.y - r.top) as f32,
                vx: ((cursor.x - old.x) as f32 / dt).clamp(-4000.0, 4000.0),
                vy: ((cursor.y - old.y) as f32 / dt).clamp(-4000.0, 4000.0),
            });
            o.place_windows(&windows, &mut local);
            o.sim.step(dt, &p, mouse);
            let empty = o.sim.is_empty();
            // The first monitor sets the pace, so it always gets a frame.
            if i == 0 || !(empty && o.cleared) {
                if let Some(s) = &o.surface {
                    gpu.draw(s, &o.sim, if i == 0 { vsync } else { 0 }, &mut columns)?;
                }
            }
            o.cleared = empty;
        }
        if stats {
            frames += 1;
            late += (refreshes > vsync as f32) as u32;
            busy += now.elapsed();
            if now - stats_from >= Duration::from_secs(1) {
                let flakes: usize = overlays.iter().map(|o| o.sim.flakes.len()).sum();
                let ledges: usize = overlays.iter().map(|o| o.sim.piles.len() - 1).sum();
                println!(
                    "fps {:.1}  late {late}  cpu/frame {:.0} us  flakes {flakes}  windows {ledges}",
                    frames as f32 / (now - stats_from).as_secs_f32(),
                    busy.as_micros() as f32 / frames as f32,
                );
                (frames, late, busy, stats_from) = (0, 0, Duration::ZERO, now);
            }
        }

        // Sleep until the screen wants the next frame. The timeout covers a sleeping display.
        if let Some(s) = &overlays[0].surface {
            WaitForSingleObject(s.ready, 100);
        }
    }
}
