//! Settings shared by the settings window and the render thread, saved to %APPDATA%\Snowfall.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

pub struct Settings {
    pub intensity: AtomicI32,
    pub speed: AtomicI32,
    pub melt: AtomicI32,
    pub wind: AtomicI32,
    pub saver: AtomicBool,
    pub paused: AtomicBool,
    pub quit: AtomicBool,
}

/// The sliders' defaults are in SLIDERS; load() fills them in.
pub static SETTINGS: Settings = Settings {
    intensity: AtomicI32::new(0),
    speed: AtomicI32::new(0),
    melt: AtomicI32::new(0),
    wind: AtomicI32::new(0),
    saver: AtomicBool::new(false),
    paused: AtomicBool::new(false),
    quit: AtomicBool::new(false),
};

pub struct Slider {
    pub key: &'static str,
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    pub default: i32,
    pub value: &'static AtomicI32,
}

pub static SLIDERS: [Slider; 4] = [
    Slider {
        key: "intensity",
        label: "Intensity",
        min: 0,
        max: 100,
        default: 40,
        value: &SETTINGS.intensity,
    },
    Slider {
        key: "speed",
        label: "Fall speed",
        min: 20,
        max: 300,
        default: 100,
        value: &SETTINGS.speed,
    },
    Slider {
        key: "melt",
        label: "Melting",
        min: 10,
        max: 400,
        default: 100,
        value: &SETTINGS.melt,
    },
    Slider {
        key: "wind",
        label: "Wind",
        min: -100,
        max: 100,
        default: 10,
        value: &SETTINGS.wind,
    },
];

fn path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Snowfall")
            .join("settings.txt"),
    )
}

pub fn reset() {
    SETTINGS.saver.store(false, Relaxed);
    for s in &SLIDERS {
        s.value.store(s.default, Relaxed);
    }
}

/// Returns false when there is no saved file yet, i.e. on first launch.
pub fn load() -> bool {
    reset();
    let Some(text) = path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return false;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<i32>() else {
            continue;
        };
        if key == "saver" {
            SETTINGS.saver.store(value != 0, Relaxed);
        } else if let Some(s) = SLIDERS.iter().find(|s| s.key == key) {
            s.value.store(value.clamp(s.min, s.max), Relaxed);
        }
    }
    true
}

pub fn save() {
    let Some(p) = path() else { return };
    let mut text = format!("saver={}\n", SETTINGS.saver.load(Relaxed) as i32);
    for s in &SLIDERS {
        text += &format!("{}={}\n", s.key, s.value.load(Relaxed));
    }
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_restores_the_defaults() {
        SETTINGS.saver.store(true, Relaxed);
        for s in &SLIDERS {
            s.value.store(s.max, Relaxed);
        }
        reset();
        assert!(!SETTINGS.saver.load(Relaxed));
        for s in &SLIDERS {
            assert_eq!(s.value.load(Relaxed), s.default);
            assert!((s.min..=s.max).contains(&s.default), "{}", s.key);
        }
    }
}
