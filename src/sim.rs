//! Snow physics. Knows nothing about Windows or the GPU, so it can be tested alone.

pub const MAX_FLAKES: usize = 2500;
/// The pile can never get taller than this fraction of the screen.
pub const MAX_PILE_FRACTION: f32 = 0.10;
/// Loose snow takes up more room than the flake that made it.
const FLUFF: f32 = 6.0;
/// Tallest pile on top of a window, before display scaling.
const MAX_LEDGE_PILE: f32 = 30.0;
/// Snow is only thrown into the air while there are fewer flakes than this.
const MAX_BEFORE_THROWING: usize = 900;
const MAX_KICKED_PER_STEP: usize = 40;

/// Exactly what the GPU reads for each flake.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Flake {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub alpha: f32,
}

#[derive(Clone, Copy)]
struct Motion {
    vx: f32,
    vy: f32,
    fall: f32,
    phase: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// 0..1
    pub intensity: f32,
    /// Multiplier, 1 = normal
    pub speed: f32,
    /// Multiplier, 1 = normal
    pub melt: f32,
    /// -1..1
    pub wind: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
}

/// A desktop window in this monitor's coordinates. Lists of these go from front to back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Win {
    pub id: isize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Snow lying on the ground (id 0) or on the top edge of a window.
pub struct Pile {
    id: isize,
    pub x: f32,
    /// The line the snow rests on.
    pub base: f32,
    pub heights: Vec<f32>,
    /// False where a window in front hides the ledge, so snow falls past.
    open: Vec<bool>,
    cap: f32,
    pub present: bool,
}

impl Pile {
    fn new(id: isize, x: f32, base: f32, columns: usize, cap: f32) -> Pile {
        Pile {
            id,
            x,
            base,
            heights: vec![0.0; columns],
            open: vec![true; columns],
            cap,
            present: false,
        }
    }
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.0
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

pub struct Sim {
    pub flakes: Vec<Flake>,
    motion: Vec<Motion>,
    /// The ground comes first, then window ledges.
    pub piles: Vec<Pile>,
    windows: Vec<Win>,
    pub cell: f32,
    /// Windows higher than this get no snow, or a maximised one would catch all of it.
    pub ceiling: f32,
    w: f32,
    h: f32,
    scale: f32,
    spawn_debt: f32,
    /// Snow knocked loose but not yet enough for a whole flake, in square pixels.
    loose: f32,
    rng: Rng,
}

impl Sim {
    pub fn new(w: f32, h: f32, scale: f32, seed: u32) -> Self {
        let cell = 4.0 * scale;
        let n = (w / cell).ceil() as usize + 1;
        Sim {
            flakes: Vec::with_capacity(MAX_FLAKES),
            motion: Vec::with_capacity(MAX_FLAKES),
            piles: vec![Pile::new(0, 0.0, h, n, h * MAX_PILE_FRACTION)],
            windows: Vec::new(),
            cell,
            ceiling: 40.0 * scale,
            w,
            h,
            scale,
            spawn_debt: 0.0,
            loose: 0.0,
            rng: Rng(seed | 1),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.flakes.is_empty() && !self.has_pile()
    }

    pub fn has_pile(&self) -> bool {
        self.piles.iter().any(|p| p.present)
    }

    pub fn set_floor(&mut self, y: f32) {
        self.piles[0].base = y;
    }

    pub fn step(&mut self, dt: f32, p: &Params, mouse: Option<Mouse>) {
        let dt = dt.clamp(0.0, 0.1);
        self.spawn(dt, p);
        self.move_flakes(dt, p, mouse);
        for i in 0..self.piles.len() {
            if self.piles[i].present {
                if let Some(m) = mouse {
                    self.plow(i, m);
                }
                settle(&mut self.piles[i], self.cell, self.scale, dt, p.melt);
            }
        }
    }

    /// Tells the snow where the windows are. Snow rides along with a window that moves, and
    /// falls off when the window closes or something covers it.
    pub fn set_windows(&mut self, windows: &[Win]) {
        if windows == self.windows.as_slice() {
            return;
        }
        self.windows.clear();
        self.windows.extend_from_slice(windows);
        let s = self.scale;
        // Stay clear of rounded corners.
        let inset = 6.0 * s;
        let mut old = self.piles.split_off(1);
        for (z, w) in windows.iter().enumerate() {
            if w.y < self.ceiling || w.y > self.piles[0].base - 30.0 * s || w.w < 100.0 * s {
                continue;
            }
            let columns = ((w.w - 2.0 * inset) / self.cell) as usize + 1;
            let x = w.x + inset;
            let mut pile = match old.iter().position(|p| p.id == w.id) {
                Some(i) => old.swap_remove(i),
                None => Pile::new(w.id, x, w.y, columns, MAX_LEDGE_PILE * s),
            };
            let moved = (pile.x - x).hypot(pile.base - w.y);
            pile.x = x;
            pile.base = w.y;
            pile.heights.resize(columns, 0.0);
            pile.open.resize(columns, true);
            for i in 0..columns {
                let cx = x + i as f32 * self.cell;
                pile.open[i] = !windows[..z]
                    .iter()
                    .any(|f| cx >= f.x && cx <= f.x + f.w && w.y > f.y && w.y <= f.y + f.h);
                if !pile.open[i] {
                    self.drop_column(&mut pile, i);
                }
            }
            if pile.present && moved > 2.0 * s {
                for _ in 0..((moved / (3.0 * s)) as usize).min(12) {
                    let i = (self.rng.next() * columns as f32) as usize;
                    self.drop_column(&mut pile, i);
                }
            }
            self.piles.push(pile);
        }
        for mut pile in old {
            for i in 0..pile.heights.len() {
                self.drop_column(&mut pile, i);
            }
        }
    }

    /// Turns one column of snow back into a falling flake.
    fn drop_column(&mut self, pile: &mut Pile, i: usize) {
        let h = std::mem::take(&mut pile.heights[i]);
        self.loose += h * self.cell;
        if h <= 0.0 {
            return;
        }
        let y = pile.base - h * self.rng.next();
        let (f, mut m) = self.new_flake(pile.x + i as f32 * self.cell, y);
        if self.flakes.len() >= MAX_BEFORE_THROWING {
            self.loose = 0.0;
        } else if self.loose >= volume(f.r) {
            self.loose -= volume(f.r);
            m.vx = self.rng.range(-40.0, 40.0) * self.scale;
            self.push(f, m);
        }
    }

    fn push(&mut self, f: Flake, m: Motion) {
        if self.flakes.len() < MAX_FLAKES {
            self.flakes.push(f);
            self.motion.push(m);
        }
    }

    fn new_flake(&mut self, x: f32, y: f32) -> (Flake, Motion) {
        // Squaring favours small, distant flakes. Bigger ones are nearer: faster, more solid.
        let depth = self.rng.next().powi(2);
        let f = Flake {
            x,
            y,
            r: (1.3 + 3.2 * depth) * self.scale,
            alpha: 0.6 + 0.4 * depth,
        };
        let m = Motion {
            vx: 0.0,
            vy: 0.0,
            fall: (45.0 + 80.0 * depth) * self.scale,
            phase: self.rng.range(0.0, std::f32::consts::TAU),
        };
        (f, m)
    }

    fn spawn(&mut self, dt: f32, p: &Params) {
        if p.intensity <= 0.0 {
            self.spawn_debt = 0.0;
            return;
        }
        let area = self.w * self.h / (self.scale * self.scale * 1920.0 * 1080.0);
        let wanted = (1000.0 * p.intensity.powf(1.5) * area).min(MAX_FLAKES as f32 * 0.8);
        let lifetime = self.h / (65.0 * self.scale * p.speed.max(0.05));
        self.spawn_debt += wanted / lifetime * dt;
        while self.spawn_debt >= 1.0 {
            self.spawn_debt -= 1.0;
            let x = self.rng.range(0.0, self.w);
            let (mut f, mut m) = self.new_flake(x, 0.0);
            f.y = -f.r * 2.0;
            m.vy = m.fall * p.speed;
            self.push(f, m);
        }
    }

    fn move_flakes(&mut self, dt: f32, p: &Params, mouse: Option<Mouse>) {
        let s = self.scale;
        let ease = (2.5 * dt).min(1.0);
        let wind = p.wind * 140.0 * s;
        let reach = 95.0 * s;
        let mut i = 0;
        while i < self.flakes.len() {
            let f = &mut self.flakes[i];
            let m = &mut self.motion[i];
            m.phase += dt * 1.6;
            if m.phase > std::f32::consts::TAU {
                m.phase -= std::f32::consts::TAU;
            }
            m.vx += (wind + m.phase.sin() * 18.0 * s - m.vx) * ease;
            m.vy += (m.fall * p.speed - m.vy) * ease;

            if let Some(c) = mouse {
                let (dx, dy) = (f.x - c.x, f.y - c.y);
                let d2 = dx * dx + dy * dy;
                if d2 < reach * reach {
                    let d = d2.sqrt().max(1.0);
                    let near = 1.0 - d / reach;
                    let push = 700.0 * s * near * dt / d;
                    let drag = (7.0 * near * dt).min(1.0);
                    m.vx += dx * push + c.vx * drag;
                    m.vy += dy * push + c.vy * drag;
                }
            }

            let from_y = f.y;
            f.x += m.vx * dt;
            f.y += m.vy * dt;
            let edge = f.r * 2.0;
            if f.x < -edge {
                f.x += self.w + 2.0 * edge;
            } else if f.x > self.w + edge {
                f.x -= self.w + 2.0 * edge;
            }

            let f = *f;
            let mut landed = false;
            for (k, pile) in self.piles.iter_mut().enumerate() {
                // Flakes already below a window's edge pass it by. Nothing passes the ground.
                if f.y < pile.base - pile.cap || (k > 0 && from_y > pile.base) {
                    continue;
                }
                let c = (f.x - pile.x) / self.cell;
                let c = if k == 0 {
                    (c.max(0.0) as usize).min(pile.heights.len() - 1)
                } else if c >= 0.0 && (c as usize) < pile.heights.len() && pile.open[c as usize] {
                    c as usize
                } else {
                    continue;
                };
                if f.y >= pile.base - pile.heights[c] {
                    deposit(pile, c, volume(f.r) / self.cell);
                    landed = true;
                    break;
                }
            }
            if landed {
                self.flakes.swap_remove(i);
                self.motion.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// The moving cursor carves the pile: some snow is thrown up, the rest is shoved ahead.
    fn plow(&mut self, pile: usize, m: Mouse) {
        let speed = m.vx.hypot(m.vy);
        let s = self.scale;
        let r = 26.0 * s;
        let Pile { x, base, cap, .. } = self.piles[pile];
        if speed < 30.0 * s || m.y + r < base - cap || m.y - r > base {
            return;
        }
        let n = self.piles[pile].heights.len() as isize;
        let first = (((m.x - x - r) / self.cell).ceil() as isize).max(0);
        let last = (((m.x - x + r) / self.cell).floor() as isize).min(n - 1);
        let mut kicked = 0;
        // Tiny scrapings add up until they make a whole flake, so stirring never creates snow.
        let mut scraped = 0.0;
        for i in first..=last {
            let column = x + i as f32 * self.cell;
            let dx = column - m.x;
            let bottom = m.y + (r * r - dx * dx).max(0.0).sqrt();
            let allowed = (base - bottom).max(0.0);
            let h = self.piles[pile].heights[i as usize];
            let excess = h - allowed;
            if excess <= 0.0 {
                continue;
            }
            self.piles[pile].heights[i as usize] = allowed;
            scraped += excess * self.cell;
            while kicked < MAX_KICKED_PER_STEP && self.flakes.len() < MAX_BEFORE_THROWING {
                let y = base - h - self.rng.range(1.0, 6.0) * s;
                let (f, mut mo) = self.new_flake(column, y);
                if scraped < volume(f.r) {
                    break;
                }
                scraped -= volume(f.r);
                mo.vx = m.vx.clamp(-1500.0 * s, 1500.0 * s) * self.rng.range(0.1, 0.5)
                    + self.rng.range(-70.0, 70.0) * s;
                mo.vy = -self.rng.range(80.0, 260.0) * s - speed.min(1500.0 * s) * 0.15;
                self.push(f, mo);
                kicked += 1;
            }
        }
        if scraped > 0.0 {
            let shoved = scraped / self.cell;
            let ahead = if m.vx >= 0.0 { last + 3 } else { first - 3 };
            let spread = 6;
            for k in -spread..=spread {
                let i = ahead + k;
                let p = &mut self.piles[pile];
                if (0..n).contains(&i) && p.open[i as usize] {
                    let h = &mut p.heights[i as usize];
                    *h = (*h + shoved / (2 * spread + 1) as f32).min(cap);
                }
            }
        }
    }
}

/// How much pile a flake of this radius makes, in square pixels.
fn volume(r: f32) -> f32 {
    std::f32::consts::PI * r * r * FLUFF
}

/// Melting, plus steep slopes slumping down.
fn settle(pile: &mut Pile, cell: f32, scale: f32, dt: f32, melt: f32) {
    let steep = cell * 0.7;
    let smooth = (1.5 * dt).min(0.2);
    let hs = &mut pile.heights;
    for i in 1..hs.len() {
        let d = hs[i] - hs[i - 1];
        let slide = d.signum() * (d.abs() - steep).max(0.0) * 0.25 + d * smooth;
        hs[i] -= slide;
        hs[i - 1] += slide;
    }
    if pile.id != 0 {
        // Snow slumps off both ends of a window.
        let last = hs.len() - 1;
        hs[0] = hs[0].min(steep);
        hs[last] = hs[last].min(steep);
    }
    let keep = 1.0 - (0.02 * melt * dt).min(1.0);
    let base = 0.3 * scale * melt * dt;
    let mut top = 0.0f32;
    for (h, open) in hs.iter_mut().zip(&pile.open) {
        *h = if *open {
            (*h * keep - base).max(0.0)
        } else {
            0.0
        };
        top = top.max(*h);
    }
    pile.present = top > 0.0;
}

/// Spreads snow over a few columns. The fuller the pile, the less of it sticks.
fn deposit(pile: &mut Pile, c: usize, amount: f32) {
    const KERNEL: [f32; 5] = [0.1, 0.2, 0.4, 0.2, 0.1];
    for (k, w) in KERNEL.iter().enumerate() {
        if let Some(h) = (c + k).checked_sub(2).and_then(|i| pile.heights.get_mut(i)) {
            *h = (*h + amount * w * (1.0 - *h / pile.cap).max(0.0)).min(pile.cap);
        }
    }
    pile.present = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;
    fn params() -> Params {
        Params {
            intensity: 0.5,
            speed: 1.0,
            melt: 1.0,
            wind: 0.0,
        }
    }
    fn run(s: &mut Sim, p: &Params, seconds: f32) {
        for _ in 0..(seconds / DT) as usize {
            s.step(DT, p, None);
        }
    }
    fn top(s: &Sim) -> f32 {
        s.piles[0].heights.iter().cloned().fold(0.0, f32::max)
    }
    fn mean(s: &Sim) -> f32 {
        s.piles[0].heights.iter().sum::<f32>() / s.piles[0].heights.len() as f32
    }

    #[test]
    fn snow_piles_up_then_levels_off() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        run(&mut s, &params(), 300.0);
        let a = mean(&s);
        run(&mut s, &params(), 120.0);
        let b = mean(&s);
        println!(
            "mean pile after 5 min {a:.1}px, 7 min {b:.1}px, flakes {}",
            s.flakes.len()
        );
        assert!(a > 5.0, "pile too small: {a}");
        assert!((a - b).abs() < a * 0.15, "still growing: {a} -> {b}");
    }

    #[test]
    fn worst_case_stays_under_the_cap() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        let p = Params {
            intensity: 1.0,
            speed: 3.0,
            melt: 0.1,
            wind: 1.0,
        };
        run(&mut s, &p, 600.0);
        println!("worst case top {:.1}px, flakes {}", top(&s), s.flakes.len());
        assert!(top(&s) <= 1080.0 * MAX_PILE_FRACTION + 1.0);
        assert!(s.flakes.len() <= MAX_FLAKES);
    }

    #[test]
    fn everything_melts_when_snow_stops() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        run(&mut s, &params(), 120.0);
        assert!(s.has_pile());
        run(
            &mut s,
            &Params {
                intensity: 0.0,
                ..params()
            },
            300.0,
        );
        assert!(
            s.is_empty(),
            "left: {} flakes, top {}",
            s.flakes.len(),
            top(&s)
        );
    }

    #[test]
    fn mouse_carves_the_pile_and_throws_snow() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        s.piles[0].heights.fill(60.0);
        s.piles[0].present = true;
        let still = Params {
            intensity: 0.0,
            ..params()
        };
        s.step(
            DT,
            &still,
            Some(Mouse {
                x: 960.0,
                y: 1060.0,
                vx: 900.0,
                vy: 0.0,
            }),
        );
        assert!(s.piles[0].heights[(960.0 / s.cell) as usize] < 30.0);
        assert!(!s.flakes.is_empty());
        assert!(s.piles[0].heights[10] > 59.0, "far snow must not move");
    }

    #[test]
    fn mouse_sweeps_falling_flakes_along() {
        let mut s = Sim::new(800.0, 600.0, 1.0, 7);
        let (mut f, m) = s.new_flake(400.0, 300.0);
        f.x = 410.0;
        s.push(f, m);
        let still = Params {
            intensity: 0.0,
            ..params()
        };
        for _ in 0..10 {
            s.step(
                DT,
                &still,
                Some(Mouse {
                    x: 400.0,
                    y: 300.0,
                    vx: 1000.0,
                    vy: 0.0,
                }),
            );
        }
        assert!(s.flakes[0].x > 430.0, "x = {}", s.flakes[0].x);
    }

    #[test]
    fn idle_mouse_leaves_the_pile_alone() {
        let mut s = Sim::new(800.0, 600.0, 1.0, 7);
        s.piles[0].heights.fill(50.0);
        s.piles[0].present = true;
        let still = Params {
            intensity: 0.0,
            ..params()
        };
        s.step(
            DT,
            &still,
            Some(Mouse {
                x: 400.0,
                y: 590.0,
                vx: 0.0,
                vy: 0.0,
            }),
        );
        assert!(s.flakes.is_empty());
        assert!(s.piles[0].heights.iter().all(|h| *h > 49.0));
    }

    fn win(id: isize, x: f32, y: f32, w: f32, h: f32) -> Win {
        Win { id, x, y, w, h }
    }

    #[test]
    fn snow_settles_on_a_window_and_not_behind_the_one_in_front() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        // Window 1 is in front and covers the right half of window 2's top edge.
        s.set_windows(&[
            win(1, 900.0, 300.0, 600.0, 500.0),
            win(2, 400.0, 500.0, 900.0, 400.0),
        ]);
        run(&mut s, &params(), 90.0);
        let (front, back) = (&s.piles[1], &s.piles[2]);
        assert!(front.heights[70] > 3.0, "front {}", front.heights[70]);
        assert!(back.heights[50] > 3.0, "visible part {}", back.heights[50]);
        assert_eq!(back.heights[180], 0.0, "hidden part must stay bare");
        assert!(front.heights.iter().all(|h| *h <= MAX_LEDGE_PILE));
        let ground = &s.piles[0].heights;
        assert!(
            ground[300] < ground[60] * 0.3,
            "ground under a window is sheltered"
        );
    }

    #[test]
    fn snow_rides_a_moving_window_and_falls_when_it_closes() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        s.set_windows(&[win(1, 400.0, 500.0, 600.0, 300.0)]);
        run(&mut s, &params(), 60.0);
        let before: f32 = s.piles[1].heights.iter().sum();
        s.set_windows(&[win(1, 410.0, 510.0, 600.0, 300.0)]);
        let after: f32 = s.piles[1].heights.iter().sum();
        assert!(after > before * 0.8 && s.piles[1].base == 510.0);
        let flakes = s.flakes.len();
        s.set_windows(&[]);
        assert_eq!(s.piles.len(), 1);
        assert!(s.flakes.len() > flakes, "snow should fall off");
    }

    #[test]
    fn maximised_windows_do_not_catch_the_snow() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        s.set_windows(&[win(1, 0.0, 0.0, 1920.0, 1040.0)]);
        assert_eq!(s.piles.len(), 1);
    }

    #[test]
    fn using_a_window_leaves_the_snow_on_top_alone() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        s.set_windows(&[win(1, 400.0, 300.0, 600.0, 500.0)]);
        s.piles[1].heights.fill(20.0);
        s.piles[1].present = true;
        let still = Params {
            intensity: 0.0,
            ..params()
        };
        s.step(
            DT,
            &still,
            Some(Mouse {
                x: 700.0,
                y: 500.0,
                vx: 900.0,
                vy: 0.0,
            }),
        );
        assert!(s.piles[1].heights[70] > 19.0);
    }

    #[test]
    fn stirring_never_creates_snow() {
        let mut s = Sim::new(1920.0, 1080.0, 1.0, 7);
        s.piles[0].heights.fill(40.0);
        s.piles[0].present = true;
        let total = |s: &Sim| {
            s.piles[0].heights.iter().sum::<f32>() * s.cell
                + s.flakes.iter().map(|f| volume(f.r)).sum::<f32>()
        };
        let before = total(&s);
        let p = Params {
            intensity: 0.0,
            speed: 1.0,
            melt: 0.0,
            wind: 0.0,
        };
        let mut most = 0;
        for i in 0..1200 {
            let a = i as f32 * 0.05;
            let m = Mouse {
                x: 960.0 + 700.0 * a.sin(),
                y: 1050.0,
                vx: 2100.0 * a.cos(),
                vy: 0.0,
            };
            s.step(DT, &p, Some(m));
            most = most.max(s.flakes.len());
        }
        println!(
            "stirring: snow {before:.0} -> {:.0}, most flakes {most}",
            total(&s)
        );
        assert!(total(&s) <= before * 1.01);
        assert!(most <= MAX_BEFORE_THROWING);
    }

    #[test]
    fn step_cost() {
        let mut s = Sim::new(2560.0, 1440.0, 1.25, 7);
        let p = Params {
            intensity: 1.0,
            ..params()
        };
        run(&mut s, &p, 40.0);
        let t = std::time::Instant::now();
        for _ in 0..600 {
            s.step(
                DT,
                &p,
                Some(Mouse {
                    x: 900.0,
                    y: 700.0,
                    vx: 100.0,
                    vy: 0.0,
                }),
            );
        }
        println!(
            "{} flakes: {:.1} us per step",
            s.flakes.len(),
            t.elapsed().as_micros() as f32 / 600.0
        );
    }
}
