//! An artificial webcam that films a screen and a hand with a mouse.
//!
//! The delay between the two is known exactly, so the tracker can be checked
//! against it. The pictures contain what makes real ones difficult: motion
//! blur, noise, glare, perspective, a rolling shutter, a display that shows
//! only 60 pictures per second, pointer acceleration, and other movement on
//! the screen.

use std::f64::consts::TAU;

use tracker::Layout;
use tracker::geometry::{Homography, Point, Rect};

pub const PAGE: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

/// Page layout close to that of the real page.
pub fn default_layout() -> Layout {
    let area = Rect::new(110.0, 90.0, 1700.0, 460.0);
    let (left, right, top, bottom) = (55.0, 1865.0, 120.0, 520.0);
    Layout {
        markers: [
            Point::new(left, top),
            Point::new(right, top),
            Point::new(right, bottom),
            Point::new(left, bottom),
        ],
        marker_size: 60.0,
        area,
        cursor_diameter: 64.0,
        screen: PAGE,
    }
}

#[derive(Clone)]
pub struct Config {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    /// Exposure time in seconds.
    pub exposure: f64,
    /// Seconds between the exposure of the first and the last image row.
    pub readout: f64,
    /// Strength of the sensor noise on a scale of 0 to 255.
    pub noise: f64,
    /// Brightness of the screen; above 1 the picture is overexposed.
    pub screen_light: f64,
    pub room_light: f64,
    /// Seconds from the movement of the mouse to the middle of the time for
    /// which the display shows it.
    pub delay: f64,
    /// Pictures per second of the display.
    pub refresh: f64,
    /// Pointer acceleration, 0 for none.
    pub acceleration: f64,
    /// Corners of the screen in the image, for a 640x360 image.
    pub screen: [Point; 4],
    /// Corners of a 60 cm x 30 cm piece of the desk in the image.
    pub desk: [Point; 4],
    /// Swing of the mouse in cm and in cycles per second.
    pub swing: f64,
    pub pace: f64,
    /// Only fingers and mouse move, palm and arm rest on the desk.
    pub fingertips: bool,
    /// The user stops moving at this time.
    pub stop_at: f64,
    /// Something else in the room moves too.
    pub distraction: bool,
    /// The cursor follows somebody else, not this mouse.
    pub unrelated: bool,
    /// The cursor moves, but this mouse does not.
    pub mouse_rests: bool,
    pub seed: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            fps: 30.0,
            exposure: 0.016,
            readout: 0.0,
            noise: 3.0,
            screen_light: 1.0,
            room_light: 0.5,
            delay: 0.08,
            refresh: 60.0,
            acceleration: 0.5,
            screen: quad([130.0, 20.0, 520.0, 14.0, 512.0, 228.0, 140.0, 226.0]),
            desk: quad([160.0, 238.0, 520.0, 238.0, 610.0, 352.0, 70.0, 352.0]),
            swing: 6.0,
            pace: 1.2,
            fingertips: false,
            stop_at: f64::MAX,
            distraction: false,
            unrelated: false,
            mouse_rests: false,
            seed: 1,
        }
    }
}

pub const fn quad(v: [f64; 8]) -> [Point; 4] {
    [
        Point::new(v[0], v[1]),
        Point::new(v[2], v[3]),
        Point::new(v[4], v[5]),
        Point::new(v[6], v[7]),
    ]
}

/// The camera picture turned by 90 degrees to the left, as if the camera
/// stood on its side. Screen and mouse are then next to each other.
pub fn turned(q: [Point; 4]) -> [Point; 4] {
    // Fit the 640x360 picture into 360 rows, keeping its proportions.
    let scale = 360.0 / 640.0;
    q.map(|p| Point::new(180.0 + p.y * scale * 1.3, 360.0 - p.x * scale))
}

type Rgb = [f64; 3];

/// A picture that can be read at any position.
#[derive(Clone)]
pub struct Texture {
    pub w: usize,
    pub h: usize,
    /// Linear light, 0 to 1.
    pub px: Vec<[f32; 3]>,
}

impl Texture {
    /// Reads a binary PPM file, for example a screenshot of the page.
    pub fn from_ppm(data: &[u8]) -> Option<Self> {
        let mut fields = Vec::new();
        let mut at = 0;
        while fields.len() < 4 {
            let start = at + data[at..].iter().position(|b| !b.is_ascii_whitespace())?;
            let end = start + data[start..].iter().position(|b| b.is_ascii_whitespace())?;
            fields.push(std::str::from_utf8(&data[start..end]).ok()?);
            at = end;
        }
        let (w, h) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
        let px = data[at + 1..]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p.map(|v| to_linear(f64::from(v)) as f32))
            .collect::<Vec<_>>();
        (fields[0] == "P6" && px.len() == w * h).then_some(Self { w, h, px })
    }

    fn at(&self, x: f64, y: f64) -> Rgb {
        let x = (x.max(0.0) as usize).min(self.w - 1);
        let y = (y.max(0.0) as usize).min(self.h - 1);
        self.px[y * self.w + x].map(f64::from)
    }
}

fn to_linear(v: f64) -> f64 {
    (v / 255.0).powf(2.2)
}

/// Pseudo-random number between 0 and 1 for a grid position.
fn hash(x: i64, y: i64, seed: u32) -> f64 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add(u64::from(seed).wrapping_mul(0x1656_67B1_9E37_79F9));
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((h ^ (h >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
}

/// Smooth random pattern between 0 and 1.
fn cloud(x: f64, y: f64, seed: u32) -> f64 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let v = |dx: i64, dy: i64| hash(x0 as i64 + dx, y0 as i64 + dy, seed);
    let top = v(0, 0) + (v(1, 0) - v(0, 0)) * sx;
    let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * sx;
    top + (bottom - top) * sy
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    All,
    Resting,
    Moving,
}

pub struct Webcam {
    pub config: Config,
    pub layout: Layout,
    page: Texture,
    /// The stand-in page has a graph and a camera picture that move.
    page_moves: bool,
    /// Page position of every pixel, if it shows the screen.
    page_at: Vec<Option<(f32, f32)>>,
    /// Desk position of every pixel in cm.
    desk_at: Vec<Option<(f32, f32)>>,
    background: Vec<[f32; 3]>,
    /// Mouse and cursor position, 1000 values per second.
    mouse: Vec<f64>,
    cursor: Vec<f64>,
}

/// The movement starts this long before the first frame.
const LEAD: f64 = 1.0;

impl Webcam {
    pub fn new(config: Config) -> Self {
        let layout = default_layout();
        let page = default_page(&layout);
        let mut webcam = Self::with_page(config, layout, page);
        webcam.page_moves = true;
        webcam
    }

    pub fn with_page(config: Config, layout: Layout, page: Texture) -> Self {
        let scale = Point::new(config.width as f64 / 640.0, config.height as f64 / 360.0);
        let place = |q: [Point; 4]| q.map(|p| Point::new(p.x * scale.x, p.y * scale.y));
        let page_rect = Rect::new(0.0, 0.0, page.w as f64, page.h as f64);
        let desk_rect = Rect::new(-30.0, -15.0, 60.0, 30.0);
        let to_page = Homography::from_points(&place(config.screen), &page_rect.corners())
            .expect("the screen has an area");
        let to_desk = Homography::from_points(&place(config.desk), &desk_rect.corners())
            .expect("the desk has an area");

        let (mouse, cursor) = movements(&config, &layout);
        let n = config.width * config.height;
        let mut webcam = Self {
            page_at: Vec::with_capacity(n),
            desk_at: Vec::with_capacity(n),
            background: Vec::with_capacity(n),
            config,
            layout,
            page,
            page_moves: false,
            mouse,
            cursor,
        };
        let screen_space = page_rect;
        for i in 0..n {
            let p = Point::new(
                (i % webcam.config.width) as f64,
                (i / webcam.config.width) as f64,
            );
            let on_page = to_page.apply(p).filter(|q| {
                (screen_space.x..screen_space.w).contains(&q.x)
                    && (screen_space.y..screen_space.h).contains(&q.y)
            });
            webcam
                .page_at
                .push(on_page.map(|q| (q.x as f32, q.y as f32)));
            let on_desk = to_desk
                .apply(p)
                .filter(|q| q.x.abs() < 60.0 && (-25.0..40.0).contains(&q.y));
            webcam
                .desk_at
                .push(on_desk.map(|q| (q.x as f32, q.y as f32)));

            // Average over a few points inside the pixel.
            let mut sum = [0.0; 3];
            for s in 0..9 {
                let p = Point::new(
                    p.x + f64::from(s % 3 - 1) / 3.0,
                    p.y + f64::from(s / 3 - 1) / 3.0,
                );
                let page = to_page.apply(p);
                let desk = to_desk.apply(p);
                let color = webcam.still(page, desk, p);
                for (s, c) in sum.iter_mut().zip(color) {
                    *s += c / 9.0;
                }
            }
            webcam.background.push(sum.map(|v| v as f32));
        }
        webcam
    }

    /// Everything that does not move.
    fn still(&self, page: Option<Point>, desk: Option<Point>, p: Point) -> Rgb {
        let (w, h) = (self.page.w as f64, self.page.h as f64);
        if let Some(q) = page {
            if (0.0..w).contains(&q.x) && (0.0..h).contains(&q.y) {
                let glow = 0.004;
                return (self.page.at(q.x, q.y)).map(|v| (v + glow) * self.config.screen_light);
            }
            // The frame of the monitor.
            if (-0.02 * w..1.02 * w).contains(&q.x) && (-0.02 * h..1.03 * h).contains(&q.y) {
                return [0.01 * self.config.room_light; 3];
            }
        }
        let light = self.config.room_light;
        if let Some(d) = desk
            && (-22.0..60.0).contains(&d.y)
        {
            // Wood: long streaks and fine grain.
            let grain =
                cloud(d.x * 0.25, d.y * 2.5, 11) * 0.6 + cloud(d.x * 2.0, d.y * 9.0, 12) * 0.4;
            let v = 0.25 + 0.25 * grain;
            return [v * light, v * 0.72 * light, v * 0.48 * light];
        }
        let v = 0.35 + 0.1 * cloud(p.x * 0.02, p.y * 0.02, 13);
        [v * light, v * light, v * 0.95 * light]
    }

    /// The mouse, the hand and the arm. Coordinates in cm, relative to the
    /// middle of the mouse, already turned with the arm.
    fn hand(&self, x: f64, y: f64, part: Part) -> Option<Rgb> {
        let light = self.config.room_light;
        let ellipse = |cx: f64, cy: f64, rx: f64, ry: f64| {
            ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) < 1.0
        };
        let fingers = [(-2.6, 0.2), (-0.9, -1.6), (0.9, -1.5), (2.7, 0.0)];
        let on_finger = fingers
            .iter()
            .any(|&(cx, cy)| ellipse(cx, cy + 1.5, 0.85, 3.6));
        let on_hand = ellipse(0.2, 5.5, 4.2, 4.5);
        let on_arm = y > 6.0 && (x - 0.3).abs() < 2.9 + 0.05 * (y - 6.0);
        let on_hand = on_hand && part != Part::Moving;
        let on_arm = on_arm && part != Part::Moving;
        let on_finger = on_finger && part != Part::Resting;
        if on_finger || on_hand || on_arm {
            if y > 13.0 {
                // A sleeve with stripes across.
                let stripe = if (y * 1.1).sin() > 0.0 { 0.12 } else { 0.05 };
                return Some([stripe * light, stripe * light, 2.2 * stripe * light]);
            }
            let edge = if on_finger && !on_hand {
                let nearest = fingers
                    .iter()
                    .map(|f| (x - f.0).abs())
                    .fold(f64::MAX, f64::min);
                1.0 - 0.45 * (nearest / 0.85).powi(2)
            } else {
                1.0
            };
            let skin =
                (0.8 + 0.2 * cloud(x * 1.3, y * 1.3, 21) + 0.1 * cloud(x * 5.0, y * 5.0, 22))
                    * edge;
            return Some([
                0.62 * skin * light,
                0.38 * skin * light,
                0.27 * skin * light,
            ]);
        }
        if part != Part::Resting && ellipse(0.0, 0.0, 3.2, 5.6) {
            let wheel = x.abs() < 0.35 && (-3.9..-2.1).contains(&y);
            let gap = x.abs() < 0.1 && y < -1.0;
            let shine = 0.05 + 0.10 * (-((x + 1.2).powi(2) + (y + 3.0).powi(2)) / 2.0).exp();
            let v = if wheel {
                0.35
            } else if gap {
                0.0
            } else {
                shine
            };
            return Some([v * light; 3]);
        }
        None
    }

    fn lookup(series: &[f64], t: f64) -> f64 {
        let i = ((t + LEAD) * 1000.0).clamp(0.0, series.len() as f64 - 2.0);
        let (k, f) = (i as usize, i.fract());
        series[k] * (1.0 - f) + series[k + 1] * f
    }

    /// Centre of the cursor that the display shows at time `t`.
    pub fn cursor_shown(&self, t: f64) -> f64 {
        let period = 1.0 / self.config.refresh;
        // Each picture stays for a full period, on average half of it late.
        let shown = (t / period).floor() * period;
        Self::lookup(&self.cursor, shown + 0.5 * period - self.config.delay)
    }

    fn color(&self, i: usize, t: f64, jitter: (f64, f64)) -> Rgb {
        let c = &self.config;
        // The hand can cover the screen, so it comes first.
        if let Some((x, y)) = self.desk_at[i] {
            let (x, y) = (
                f64::from(x) + 0.12 * jitter.0,
                f64::from(y) + 0.12 * jitter.1,
            );
            let position = Self::lookup(&self.mouse, t);
            if c.fingertips {
                let palm = self.hand(x, y, Part::Resting);
                let color = palm.or_else(|| self.hand(x - position, y, Part::Moving));
                if let Some(color) = color {
                    return color;
                }
            }
            // The arm turns around the elbow, 30 cm behind the mouse.
            let elbow = Point::new(8.0, 28.0);
            let angle = position / 30.0;
            let (dx, dy) = (x - elbow.x, y - elbow.y);
            let (sin, cos) = angle.sin_cos();
            let (u, v) = (cos * dx + sin * dy, -sin * dx + cos * dy);
            if !c.fingertips
                && let Some(color) = self.hand(u, v + 30.0, Part::All)
            {
                return color;
            }
        }
        let still = self.background[i].map(f64::from);
        if let Some((x, y)) = self.page_at[i] {
            let (x, y) = (f64::from(x) + jitter.0, f64::from(y) + jitter.1);
            let a = self.layout.area;
            if (a.x..a.x + a.w).contains(&x) && (a.y..a.y + a.h).contains(&y) {
                let center = Point::new(self.cursor_shown(t), a.y + 0.55 * a.h);
                if center.distance(Point::new(x, y)) < self.layout.cursor_diameter / 2.0 {
                    return [1.004 * c.screen_light; 3];
                }
            } else if self.page_moves
                && (1480.0..1860.0).contains(&x)
                && (700.0..915.0).contains(&y)
            {
                // The page shows the camera picture, some time later.
                let at = Self::lookup(&self.mouse, t - 0.12);
                let d = (x - 1690.0 - 9.0 * at).hypot(y - 870.0);
                let v = if d < 40.0 { 0.4 } else { 0.05 };
                return [v * c.screen_light; 3];
            } else if self.page_moves && (560.0..1400.0).contains(&x) && (700.0..915.0).contains(&y)
            {
                // A graph that moves along.
                let wave = 807.0 - 60.0 * (0.03 * x + 6.0 * t).sin();
                if (y - wave).abs() < 4.0 {
                    return [0.5 * c.screen_light; 3];
                }
            }
        } else if c.distraction && i / c.width < c.height * 6 / 10 {
            // Somebody walks up and down next to the screen.
            let (px, py) = ((i % c.width) as f64, (i / c.width) as f64);
            let x = 0.9 + 0.05 * (TAU * 0.7 * t).sin();
            let d = px / c.width as f64 - x;
            if d.abs() < 0.04 {
                let v = 0.1 + 0.4 * cloud(d * 90.0, py * 0.15, 31);
                return [
                    v * c.room_light,
                    0.5 * v * c.room_light,
                    0.5 * v * c.room_light,
                ];
            }
        }
        still
    }

    /// Time stamp of a frame: the middle of its exposure in the first row.
    pub fn time(&self, frame: usize) -> f64 {
        frame as f64 / self.config.fps
    }

    /// Renders one frame as RGBA.
    pub fn frame(&self, frame: usize) -> Vec<u8> {
        const EXPOSURES: usize = 6;
        let c = &self.config;
        let (w, h) = (c.width, c.height);
        let mut light = vec![[0.0_f32; 3]; w * h];
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let rows = h.div_ceil(threads);
        std::thread::scope(|scope| {
            for (part, chunk) in light.chunks_mut(rows * w).enumerate() {
                scope.spawn(move || {
                    for (k, out) in chunk.iter_mut().enumerate() {
                        let i = part * rows * w + k;
                        let row = (i / w) as f64 / h as f64;
                        let mut sum = [0.0; 3];
                        for e in 0..EXPOSURES {
                            let s = (e as f64 + 0.5) / EXPOSURES as f64 - 0.5;
                            let t = self.time(frame) + row * c.readout + s * c.exposure;
                            let jitter = (
                                2.0 * hash(i as i64, e as i64, 41) - 1.0,
                                2.0 * hash(i as i64, e as i64, 42) - 1.0,
                            );
                            for (s, v) in sum.iter_mut().zip(self.color(i, t, jitter)) {
                                *s += v / EXPOSURES as f64;
                            }
                        }
                        *out = sum.map(|v| v as f32);
                    }
                });
            }
        });
        // The lens blurs a little and spreads bright light widely.
        let sharp = blur(&light, w, h, &[0.25, 0.5, 0.25]);
        let wide = blur(&light, w, h, &[1.0 / 13.0; 13]);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for i in 0..w * h {
            for channel in 0..3 {
                let v = f64::from(sharp[i][channel]) + 0.02 * f64::from(wide[i][channel]);
                let v = 255.0 * v.min(1.0).powf(1.0 / 2.2);
                let key = (i * 3 + channel) as i64;
                let salt = c.seed.wrapping_mul(7919);
                // Sum of uniform numbers, close to a normal distribution.
                let random = (hash(key, frame as i64, salt) * (1_u64 << 48) as f64) as u64;
                let noise = (0..4)
                    .map(|n| (random >> (12 * n) & 0xFFF) as f64 / 4096.0 - 0.5)
                    .sum::<f64>()
                    * 1.73;
                rgba.push((v + c.noise * noise).round().clamp(0.0, 255.0) as u8);
            }
            rgba.push(255);
        }
        rgba
    }

    /// Mean image row, as a fraction of the height, where the mouse and the
    /// cursor appear. With a rolling shutter these are filmed at different
    /// times.
    pub fn rows(&self) -> (f64, f64) {
        let c = &self.config;
        let a = self.layout.area;
        let cursor = Point::new(a.x + a.w / 2.0, a.y + 0.55 * a.h);
        let nearest = |positions: &[Option<(f32, f32)>], p: Point| {
            let distance = |q: &Option<(f32, f32)>| {
                q.map_or(f64::MAX, |q| {
                    p.distance(Point::new(f64::from(q.0), f64::from(q.1)))
                })
            };
            let best = (0..positions.len())
                .min_by(|&a, &b| distance(&positions[a]).total_cmp(&distance(&positions[b])));
            (best.unwrap_or(0) / c.width) as f64 / c.height as f64
        };
        (
            nearest(&self.desk_at, Point::new(8.0, 0.0)),
            nearest(&self.page_at, cursor),
        )
    }
}

/// Mouse positions in cm and cursor positions in CSS pixels, once per
/// millisecond.
fn movements(config: &Config, layout: &Layout) -> (Vec<f64>, Vec<f64>) {
    // People do not move like a clock: pace and swing vary.
    let motion = |t: f64, seed: u32| {
        let wander = |speed: f64, s: u32| 2.0 * cloud(t * speed + 100.0, 0.5, seed * 100 + s) - 1.0;
        let phase = TAU * config.pace * t + 1.3 * wander(0.7, 1);
        let still = 1.0 - ((t - config.stop_at) / 0.3).clamp(0.0, 1.0);
        still * (config.swing * (1.0 + 0.25 * wander(0.9, 2)) * phase.sin() + wander(0.5, 3))
    };
    let n = 60_000;
    let time = |i: usize| i as f64 / 1000.0 - LEAD;
    let mouse: Vec<f64> = (0..n).map(|i| motion(time(i), config.seed)).collect();
    let source: Vec<f64> = if config.unrelated {
        (0..n)
            .map(|i| motion(0.83 * time(i) + 7.0, config.seed + 50))
            .collect()
    } else {
        mouse.clone()
    };
    let middle = layout.area.x + layout.area.w / 2.0;
    let half = layout.area.w / 2.0;
    // The cursor sums up the steps of the mouse, faster ones count more.
    let mut x = middle;
    let base = 0.42 * half / config.swing;
    let typical = TAU * config.pace * config.swing;
    let mut cursor = Vec::with_capacity(n);
    for i in 0..n {
        if i > 0 {
            let step = source[i] - source[i - 1];
            let speed = step.abs() * 1000.0 / typical;
            let gain = base * (1.0 + config.acceleration * (speed - 0.6));
            x += gain * step;
        }
        cursor.push(x);
    }
    // The user keeps the cursor inside the box. Taking away a centred mean does
    // that without shifting the movement in time.
    let half_width = 2000;
    let mut sums = Vec::with_capacity(n + 1);
    sums.push(0.0);
    for x in &cursor {
        sums.push(sums[sums.len() - 1] + x);
    }
    let centered = (0..n)
        .map(|i| {
            let r = half_width.min(i).min(n - 1 - i);
            cursor[i] - (sums[i + r + 1] - sums[i - r]) / (2 * r + 1) as f64 + middle
        })
        .collect();
    let mouse = if config.mouse_rests {
        vec![0.0; n]
    } else {
        mouse
    };
    (mouse, centered)
}

fn blur(source: &[[f32; 3]], w: usize, h: usize, kernel: &[f32]) -> Vec<[f32; 3]> {
    let r = kernel.len() / 2;
    let pass = |source: &[[f32; 3]], at: &dyn Fn(usize, usize, usize) -> usize| {
        let mut out = vec![[0.0; 3]; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0.0; 3];
                for (k, weight) in kernel.iter().enumerate() {
                    let v = source[at(x, y, k)];
                    for c in 0..3 {
                        sum[c] += weight * v[c];
                    }
                }
                out[y * w + x] = sum;
            }
        }
        out
    };
    let rows = pass(source, &|x, y, k| {
        y * w + (x + k).saturating_sub(r).min(w - 1)
    });
    pass(&rows, &|x, y, k| {
        (y + k).saturating_sub(r).min(h - 1) * w + x
    })
}

/// A stand-in for the real page.
fn default_page(layout: &Layout) -> Texture {
    let (w, h) = (PAGE.w as usize, PAGE.h as usize);
    let mut px = vec![[0.012_f32, 0.014, 0.018]; w * h];
    let mut fill = |r: Rect, color: [f32; 3]| {
        for y in r.y as usize..((r.y + r.h) as usize).min(h) {
            for x in r.x as usize..((r.x + r.w) as usize).min(w) {
                px[y * w + x] = color;
            }
        }
    };
    fill(layout.area, [0.0; 3]);
    // Instructions in the box, and text around it.
    for word in 0..9 {
        let x = 700.0 + 60.0 * f64::from(word);
        fill(Rect::new(x, 300.0, 44.0, 18.0), [0.15; 3]);
    }
    for line in 0..5 {
        for word in 0..12 {
            let x = 60.0 + 37.0 * f64::from(word);
            let y = 700.0 + 40.0 * f64::from(line);
            fill(Rect::new(x, y, 28.0, 12.0), [0.5; 3]);
        }
    }
    for (i, m) in layout.markers.iter().enumerate() {
        let half = layout.marker_size / 2.0;
        let color = if i < 2 {
            [1.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        fill(
            Rect::new(m.x - half, m.y - half, 2.0 * half, 2.0 * half),
            color,
        );
    }
    Texture { w, h, px }
}

/// Scenes with different difficulties, by name.
pub fn scenes() -> Vec<(&'static str, Config)> {
    let base = Config::default;
    let side = Config {
        screen: quad([60.0, 60.0, 330.0, 20.0, 345.0, 190.0, 85.0, 270.0]),
        desk: quad([150.0, 262.0, 470.0, 170.0, 620.0, 270.0, 250.0, 420.0]),
        ..base()
    };
    vec![
        ("standard, 80 ms", base()),
        (
            "20 ms",
            Config {
                delay: 0.02,
                seed: 2,
                ..base()
            },
        ),
        (
            "45 ms",
            Config {
                delay: 0.045,
                seed: 3,
                ..base()
            },
        ),
        (
            "150 ms",
            Config {
                delay: 0.15,
                seed: 4,
                ..base()
            },
        ),
        (
            "fingertips only",
            Config {
                fingertips: true,
                swing: 2.0,
                pace: 1.5,
                seed: 23,
                ..base()
            },
        ),
        (
            "60 fps camera",
            Config {
                fps: 60.0,
                exposure: 0.008,
                seed: 5,
                ..base()
            },
        ),
        (
            "15 fps, dark room",
            Config {
                fps: 15.0,
                exposure: 0.05,
                noise: 9.0,
                room_light: 0.12,
                seed: 6,
                ..base()
            },
        ),
        (
            "long exposure",
            Config {
                exposure: 0.032,
                seed: 7,
                ..base()
            },
        ),
        (
            "overexposed screen",
            Config {
                screen_light: 6.0,
                seed: 8,
                ..base()
            },
        ),
        (
            "dim screen",
            Config {
                screen_light: 0.25,
                seed: 9,
                ..base()
            },
        ),
        (
            "strong acceleration",
            Config {
                acceleration: 1.0,
                seed: 10,
                ..base()
            },
        ),
        (
            "no acceleration",
            Config {
                acceleration: 0.0,
                seed: 11,
                ..base()
            },
        ),
        (
            "camera at the side",
            Config {
                seed: 12,
                ..side.clone()
            },
        ),
        (
            "small and slow",
            Config {
                swing: 3.0,
                pace: 0.7,
                seed: 13,
                ..base()
            },
        ),
        (
            "wide and fast",
            Config {
                swing: 9.0,
                pace: 1.8,
                seed: 14,
                ..base()
            },
        ),
        (
            "somebody walks by",
            Config {
                distraction: true,
                seed: 15,
                ..base()
            },
        ),
        (
            "144 Hz display",
            Config {
                refresh: 144.0,
                delay: 0.03,
                seed: 16,
                ..base()
            },
        ),
        (
            "rolling shutter 25 ms",
            Config {
                readout: 0.025,
                seed: 17,
                ..base()
            },
        ),
        (
            "rolling, camera turned",
            Config {
                readout: 0.025,
                seed: 18,
                screen: turned(base().screen),
                desk: turned(base().desk),
                ..base()
            },
        ),
        (
            "camera turned",
            Config {
                seed: 19,
                screen: turned(base().screen),
                desk: turned(base().desk),
                ..base()
            },
        ),
        (
            "1280 x 720",
            Config {
                width: 1280,
                height: 720,
                seed: 20,
                ..base()
            },
        ),
        (
            "unrelated movement",
            Config {
                unrelated: true,
                seed: 21,
                ..base()
            },
        ),
        (
            "mouse stands still",
            Config {
                mouse_rests: true,
                seed: 22,
                ..base()
            },
        ),
    ]
}
