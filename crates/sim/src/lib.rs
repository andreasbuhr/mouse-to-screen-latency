//! An artificial webcam that films a desk with a screen, and a hand with a
//! mouse.
//!
//! The delay between the two is known exactly, so the tracker can be checked
//! against it. The pictures contain what makes real ones difficult: a camera
//! that shakes in the hand of the user, motion blur, noise, glare, perspective,
//! a rolling shutter, a display that shows only 60 pictures per second, pointer
//! acceleration, and other movement on the screen and next to it.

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
    /// Share of each colour that the other two colour channels see as well.
    /// Together with too much light it turns every colour white.
    pub leak: f64,
    /// Seconds from the movement of the mouse to the middle of the time for
    /// which the display shows it.
    pub delay: f64,
    /// Pictures per second of the display.
    pub refresh: f64,
    /// Pointer acceleration, 0 for none.
    pub acceleration: f64,
    pub camera: Camera,
    /// Trembling of the hand that holds the camera, in degrees; 0 for a camera
    /// on a stand.
    pub tremble: f64,
    /// The body moves the camera to and fro in time with the mouse, by this
    /// many cm. This is the worst kind of movement, because it looks like the
    /// one that is measured.
    pub sway: f64,
    /// Slow wandering of the camera in cm.
    pub wander: f64,
    /// Contrast of the wood of the desk, 1 for clearly visible grain.
    pub grain: f64,
    /// A keyboard and other things lie on the desk.
    pub clutter: bool,
    /// Swing of the mouse in cm and in cycles per second.
    pub swing: f64,
    pub pace: f64,
    /// Only fingers and mouse move, palm and arm rest on the desk.
    pub fingertips: bool,
    /// The user stops moving at this time.
    pub stop_at: f64,
    /// The picture on another screen next to this one keeps changing.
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
            leak: 0.08,
            delay: 0.08,
            refresh: 60.0,
            acceleration: 0.5,
            camera: Camera::default(),
            tremble: 0.0,
            sway: 0.0,
            wander: 0.0,
            grain: 1.0,
            clutter: false,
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

/// Positions in the room in cm: x to the right, y away from the user, z up. The
/// middle of the mouse swing is at the origin, on the desk.
type Spot = [f64; 3];

/// Upper left corner of the screen, its width, and how far it leans back.
const SCREEN: (Spot, f64, f64) = ([-36.0, 34.0, 44.0], 60.0, 0.1);

#[derive(Clone, Copy)]
pub struct Camera {
    pub at: Spot,
    /// The camera points here.
    pub target: Spot,
    /// Rotation around the viewing direction in degrees.
    pub roll: f64,
    /// Horizontal angle of view in degrees.
    pub view: f64,
}

impl Default for Camera {
    /// Over the right shoulder of the user.
    fn default() -> Self {
        Self {
            at: [8.0, -84.0, 64.0],
            target: [-4.0, 14.0, 20.0],
            roll: 0.0,
            view: 62.0,
        }
    }
}

/// A camera at one moment, ready to map points to the picture.
struct Projection {
    at: Spot,
    right: Spot,
    down: Spot,
    forward: Spot,
    focal: f64,
    middle: Point,
}

fn sub(a: Spot, b: Spot) -> Spot {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Spot, b: Spot) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn outer(a: Spot, b: Spot) -> Spot {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: Spot) -> Spot {
    let length = dot(a, a).sqrt();
    a.map(|v| v / length)
}

impl Projection {
    /// `turn` is an additional rotation in degrees: right, down, clockwise.
    fn new(camera: &Camera, shift: Spot, turn: Spot, w: usize, h: usize) -> Self {
        let at = [0, 1, 2].map(|i| camera.at[i] + shift[i]);
        let target = [0, 1, 2].map(|i| camera.target[i] + shift[i]);
        let forward = unit(sub(target, at));
        let right = unit(outer(forward, [0.0, 0.0, 1.0]));
        let down = outer(forward, right);
        let mix = |a: Spot, b: Spot, angle: f64| {
            let (sin, cos) = angle.to_radians().sin_cos();
            [0, 1, 2].map(|i| cos * a[i] + sin * b[i])
        };
        // First to the side, then down, then around the viewing direction.
        let (f, r) = (mix(forward, right, turn[0]), mix(right, forward, -turn[0]));
        let (f, d) = (mix(f, down, turn[1]), mix(down, f, -turn[1]));
        let roll = camera.roll + turn[2];
        let (r, d) = (mix(r, d, roll), mix(d, r, -roll));
        // The angle of view belongs to the longer side of the picture.
        let focal = w as f64 / 2.0 / (camera.view.to_radians() / 2.0).tan();
        let middle = Point::new(w as f64 / 2.0 - 0.5, h as f64 / 2.0 - 0.5);
        Self {
            at,
            right: r,
            down: d,
            forward: f,
            focal,
            middle,
        }
    }

    fn apply(&self, p: Spot) -> Point {
        let d = sub(p, self.at);
        let depth = dot(d, self.forward).max(1.0);
        Point::new(
            self.middle.x + self.focal * dot(d, self.right) / depth,
            self.middle.y + self.focal * dot(d, self.down) / depth,
        )
    }
}

fn on_desk(u: f64, v: f64) -> Spot {
    [u, -v, 0.0]
}

/// `x` and `y` run from 0 to 1 over the page.
fn on_screen(x: f64, y: f64, ratio: f64) -> Spot {
    let (corner, width, lean) = SCREEN;
    let down = y * width * ratio;
    [
        corner[0] + x * width,
        corner[1] - down * lean.sin(),
        corner[2] - down * lean.cos(),
    ]
}

/// The mapping from the picture to the page, the desk and the wall.
struct Views {
    page: Homography,
    desk: Homography,
    wall: Homography,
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
    /// Brightness of the markers, see `Tracker::marker_light`.
    pub marker_light: f64,
    /// The stand-in page has a graph and a camera picture that move.
    page_moves: bool,
    /// The desk with everything that lies on it, `GRAIN` pixels per cm.
    desk: Texture,
    /// Mouse and cursor position, 1000 values per second.
    mouse: Vec<f64>,
    cursor: Vec<f64>,
}

/// The movement starts this long before the first frame.
const LEAD: f64 = 1.0;
/// Pixels per cm of the desk picture, and its extent in cm.
const GRAIN: f64 = 16.0;
const DESK: Rect = Rect::new(-70.0, -60.0, 140.0, 100.0);

impl Webcam {
    pub fn new(config: Config) -> Self {
        let layout = default_layout();
        let page = default_page(&layout);
        let mut webcam = Self::with_page(config, layout, page);
        webcam.page_moves = true;
        webcam
    }

    pub fn with_page(config: Config, layout: Layout, page: Texture) -> Self {
        let (mouse, cursor) = movements(&config, &layout);
        let desk = desk_picture(&config);
        Self {
            config,
            layout,
            page,
            marker_light: 1.0,
            page_moves: false,
            desk,
            mouse,
            cursor,
        }
    }

    /// Where the camera is and where it points at time `t`.
    fn projection(&self, t: f64) -> Projection {
        let c = &self.config;
        let wave = |speed: f64, n: u32| {
            2.0 * cloud((t + 50.0) * speed, 0.5, c.seed * 1000 + 500 + n) - 1.0
        };
        // Trembling is mostly rotation, a mix of slow and fast.
        let tremble = |n: u32| {
            c.tremble * (0.7 * wave(1.5, n) + 0.35 * wave(5.0, n + 10) + 0.12 * wave(16.0, n + 20))
        };
        let step = c.sway * Self::lookup(&self.mouse, t + 0.2) / c.swing.max(0.1);
        let shift = [
            step + c.wander * wave(0.35, 1),
            0.3 * step + c.wander * wave(0.3, 2),
            c.wander * wave(0.4, 3),
        ];
        // Swaying turns the camera a little, too.
        let turn = [tremble(4) + 0.25 * step, tremble(5), 0.7 * tremble(6)];
        Projection::new(&c.camera, shift, turn, c.width, c.height)
    }

    fn views(&self, t: f64) -> Views {
        let eye = self.projection(t);
        let (w, h) = (self.page.w as f64, self.page.h as f64);
        let from = |spots: [Spot; 4], to: Rect| {
            Homography::from_points(&spots.map(|p| eye.apply(p)), &to.corners())
                .expect("the camera sees an area")
        };
        let ratio = h / w;
        Views {
            page: from(
                [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
                    .map(|(x, y)| on_screen(x, y, ratio)),
                Rect::new(0.0, 0.0, w, h),
            ),
            desk: from(
                [(-20.0, -20.0), (20.0, -20.0), (20.0, 10.0), (-20.0, 10.0)]
                    .map(|(u, v)| on_desk(u, v)),
                Rect::new(-20.0, -20.0, 40.0, 30.0),
            ),
            wall: from(
                [(-50.0, 80.0), (50.0, 80.0), (50.0, 0.0), (-50.0, 0.0)].map(|(x, z)| [x, 60.0, z]),
                Rect::new(-50.0, -80.0, 100.0, 80.0),
            ),
        }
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

    /// Light from the direction of an image point.
    fn color(&self, views: &Views, p: Point, t: f64) -> Rgb {
        let c = &self.config;
        let light = c.room_light;
        let desk = views.desk.apply(p);
        // The hand can cover the screen, so it comes first.
        if let Some(q) = desk
            && q.x.abs() < 60.0
            && (-25.0..40.0).contains(&q.y)
        {
            let position = Self::lookup(&self.mouse, t);
            if c.fingertips {
                let palm = self.hand(q.x, q.y, Part::Resting);
                let color = palm.or_else(|| self.hand(q.x - position, q.y, Part::Moving));
                if let Some(color) = color {
                    return color;
                }
            }
            // The arm turns around the elbow, 30 cm behind the mouse.
            let elbow = Point::new(8.0, 28.0);
            let (sin, cos) = (position / 30.0).sin_cos();
            let (dx, dy) = (q.x - elbow.x, q.y - elbow.y);
            let (u, v) = (cos * dx + sin * dy, -sin * dx + cos * dy);
            if !c.fingertips
                && let Some(color) = self.hand(u, v + 30.0, Part::All)
            {
                return color;
            }
        }
        if let Some(q) = views.page.apply(p) {
            let (w, h) = (self.page.w as f64, self.page.h as f64);
            if (0.0..w).contains(&q.x) && (0.0..h).contains(&q.y) {
                return self.on_page(q, t).map(|v| (v + 0.004) * c.screen_light);
            }
            // The frame of the monitor and its foot.
            let frame =
                (-0.02 * w..1.02 * w).contains(&q.x) && (-0.02 * h..1.03 * h).contains(&q.y);
            let foot = (0.46 * w..0.54 * w).contains(&q.x) && (h..1.3 * h).contains(&q.y);
            if frame || foot {
                return [0.01 * light; 3];
            }
            if c.distraction
                && (-0.75 * w..-0.05 * w).contains(&q.x)
                && (0.05 * h..0.95 * h).contains(&q.y)
            {
                // Another screen. Its text scrolls in steps.
                let line = (q.y / 24.0 + (t * 3.0).floor() * 4.0).floor();
                let word = (q.x / 40.0).floor();
                let ink = q.y % 24.0 > 10.0 && hash(word as i64, line as i64, 61) > 0.5;
                return [if ink { 0.6 } else { 0.03 } * c.screen_light; 3];
            }
        }
        if let Some(q) = desk
            && (-42.0..DESK.y + DESK.h).contains(&q.y)
        {
            let texel = self.desk.at((q.x - DESK.x) * GRAIN, (q.y - DESK.y) * GRAIN);
            return texel.map(|v| v * light);
        }
        // The wall, with the edges of a few panels.
        let q = views.wall.apply(p).unwrap_or_default();
        let edge = q.x.rem_euclid(47.0) < 0.5 || q.y.rem_euclid(31.0) < 0.5;
        let v = if edge { 0.15 } else { 0.35 + 0.0006 * q.y };
        [v * light, v * light, v * 0.95 * light]
    }

    fn on_page(&self, q: Point, t: f64) -> Rgb {
        let a = self.layout.area;
        let Point { x, y } = q;
        if (a.x..a.x + a.w).contains(&x) && (a.y..a.y + a.h).contains(&y) {
            let center = Point::new(self.cursor_shown(t), a.y + 0.55 * a.h);
            if center.distance(q) < self.layout.cursor_diameter / 2.0 {
                return [1.0; 3];
            }
        } else if self.page_moves && (700.0..915.0).contains(&y) {
            if (1480.0..1860.0).contains(&x) {
                // The page shows the camera picture, some time later.
                let at = Self::lookup(&self.mouse, t - 0.12);
                let d = (x - 1690.0 - 9.0 * at).hypot(y - 870.0);
                return [if d < 40.0 { 0.4 } else { 0.05 }; 3];
            } else if (560.0..1400.0).contains(&x) {
                // A graph that moves along.
                let wave = 807.0 - 60.0 * (0.03 * x + 6.0 * t).sin();
                if (y - wave).abs() < 4.0 {
                    return [0.5; 3];
                }
            }
        }
        let color = self.page.at(x, y);
        let half = self.layout.marker_size / 2.0;
        let on_marker = |m: &Point| (x - m.x).abs() < half && (y - m.y).abs() < half;
        if self.marker_light < 1.0 && self.layout.markers.iter().any(on_marker) {
            return color.map(|v| v * to_linear(255.0 * self.marker_light));
        }
        color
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
        let moment = |row: usize, e: usize| {
            let s = (e as f64 + 0.5) / EXPOSURES as f64 - 0.5;
            self.time(frame) + row as f64 / h as f64 * c.readout + s * c.exposure
        };
        // Points inside a pixel, one for each part of the exposure.
        let inside = [
            (0.0, 0.33),
            (-0.33, -0.17),
            (0.17, -0.42),
            (-0.17, 0.08),
            (0.42, 0.17),
            (-0.42, -0.33),
        ];
        std::thread::scope(|scope| {
            for (part, chunk) in light.chunks_mut(rows * w).enumerate() {
                scope.spawn(move || {
                    let mut views: Vec<Views> = Vec::new();
                    for (k, line) in chunk.chunks_mut(w).enumerate() {
                        let row = part * rows + k;
                        // With a rolling shutter every row has its own time.
                        if views.is_empty() || c.readout > 0.0 {
                            views = (0..EXPOSURES).map(|e| self.views(moment(row, e))).collect();
                        }
                        for (x, out) in line.iter_mut().enumerate() {
                            let mut sum = [0.0; 3];
                            for (e, views) in views.iter().enumerate() {
                                let (dx, dy) = inside[e];
                                let p = Point::new(x as f64 + dx, row as f64 + dy);
                                for (s, v) in
                                    sum.iter_mut().zip(self.color(views, p, moment(row, e)))
                                {
                                    *s += v / EXPOSURES as f64;
                                }
                            }
                            *out = sum.map(|v| v as f32);
                        }
                    }
                });
            }
        });
        let k = c.leak as f32;
        for v in &mut light {
            let sum: f32 = v.iter().sum();
            *v = v.map(|v| (1.0 - 2.0 * k) * v + k * (sum - v));
        }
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

    /// Where the markers really are in a frame.
    pub fn markers(&self, frame: usize) -> [Point; 4] {
        let (w, h) = (self.page.w as f64, self.page.h as f64);
        let eye = self.projection(self.time(frame));
        self.layout
            .markers
            .map(|m| eye.apply(on_screen(m.x / w, m.y / h, h / w)))
    }

    /// The place on the desk, in cm, that an image point of a frame shows.
    pub fn desk_position(&self, p: Point, frame: usize) -> Point {
        let views = self.views(self.time(frame));
        views.desk.apply(p).unwrap_or_default()
    }

    /// Mean image row, as a fraction of the height, where the mouse and the
    /// cursor appear. With a rolling shutter these are filmed at different
    /// times.
    pub fn rows(&self) -> (f64, f64) {
        let a = self.layout.area;
        let (w, h) = (self.page.w as f64, self.page.h as f64);
        let eye = self.projection(0.0);
        let row = |p: Spot| eye.apply(p).y / self.config.height as f64;
        (
            // The arm holds the mouse a little to the right.
            row(on_desk(
                if self.config.fingertips { 0.0 } else { 8.0 },
                -2.0,
            )),
            row(on_screen(
                (a.x + a.w / 2.0) / w,
                (a.y + 0.55 * a.h) / h,
                h / w,
            )),
        )
    }
}

/// Wood with streaks and fine grain, and things that lie on it.
fn desk_picture(config: &Config) -> Texture {
    let (w, h) = ((DESK.w * GRAIN) as usize, (DESK.h * GRAIN) as usize);
    let mut px = Vec::with_capacity(w * h);
    for j in 0..h {
        for i in 0..w {
            let (u, v) = (DESK.x + i as f64 / GRAIN, DESK.y + j as f64 / GRAIN);
            let grain = cloud(u * 0.25, v * 2.5, 11) * 0.6 + cloud(u * 2.0, v * 9.0, 12) * 0.4;
            let tone = 0.375 + 0.25 * config.grain * (grain - 0.5);
            let mut color = [tone, 0.8 * tone, 0.6 * tone];
            if config.clutter {
                let keys = (-46.0..-9.0).contains(&u) && (0.0..13.0).contains(&v);
                let edge = u.rem_euclid(1.9) < 0.25 || v.rem_euclid(1.9) < 0.25;
                let letter = (0.7..1.1).contains(&u.rem_euclid(1.9))
                    && (0.6..1.2).contains(&v.rem_euclid(1.9));
                if keys {
                    color = [if letter {
                        0.5
                    } else if edge {
                        0.004
                    } else {
                        0.02
                    }; 3];
                } else if (u + 38.0).hypot(v + 8.0) < 1.6 || (u - 26.0).hypot(v + 12.0) < 2.5 {
                    color = [0.5, 0.1, 0.12];
                } else if u.hypot(v - 1.0) < 12.0 {
                    // A mouse pad with a colourful picture.
                    let tone = cloud(u * 0.5, v * 0.5, 71);
                    color = [
                        0.1 + 0.4 * tone,
                        0.1 + 0.3 * cloud(u * 0.7, v * 0.6, 72),
                        0.1,
                    ];
                }
            }
            px.push(color.map(|v| v as f32));
        }
    }
    Texture { w, h, px }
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
    // Icons of the browser and of the system, in all colours.
    for i in 0..24_u32 {
        let color = [0, 1, 2].map(|c| hash(i64::from(i), c, 91).powi(2) as f32);
        fill(
            Rect::new(60.0 + 75.0 * f64::from(i), 1010.0, 50.0, 50.0),
            color,
        );
        fill(
            Rect::new(400.0 + 50.0 * f64::from(i), 22.0, 24.0, 24.0),
            color,
        );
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

/// A camera in the hand of the user.
pub fn handheld() -> Config {
    Config {
        tremble: 0.8,
        sway: 0.6,
        wander: 1.5,
        clutter: true,
        ..Config::default()
    }
}

/// Scenes with different difficulties, by name.
pub fn scenes() -> Vec<(&'static str, Config)> {
    let base = Config::default;
    let side = Camera {
        at: [66.0, -58.0, 60.0],
        target: [-2.0, 14.0, 18.0],
        ..Camera::default()
    };
    let on_side = Camera {
        roll: 90.0,
        at: [8.0, -62.0, 66.0],
        target: [-4.0, 14.0, 18.0],
        ..Camera::default()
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
                camera: side,
                seed: 12,
                ..base()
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
            "another screen",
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
                camera: on_side,
                ..base()
            },
        ),
        (
            "camera turned",
            Config {
                seed: 19,
                camera: on_side,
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
            "laptop in a dim room",
            Config {
                screen_light: 9.0,
                room_light: 0.25,
                noise: 5.0,
                seed: 30,
                ..handheld()
            },
        ),
        (
            "dazzling laptop",
            Config {
                screen_light: 25.0,
                room_light: 0.25,
                noise: 5.0,
                leak: 0.12,
                seed: 29,
                ..handheld()
            },
        ),
        (
            "in the hand",
            Config {
                seed: 31,
                ..handheld()
            },
        ),
        (
            "in the hand, 20 ms",
            Config {
                delay: 0.02,
                seed: 32,
                ..handheld()
            },
        ),
        (
            "in the hand, plain desk",
            Config {
                clutter: false,
                grain: 0.15,
                seed: 33,
                ..handheld()
            },
        ),
        (
            "in a shaky hand",
            Config {
                tremble: 2.0,
                sway: 1.0,
                wander: 3.0,
                seed: 34,
                ..handheld()
            },
        ),
        (
            "in the hand, 60 fps",
            Config {
                fps: 60.0,
                exposure: 0.008,
                seed: 35,
                ..handheld()
            },
        ),
        (
            "in the hand, 2 screens",
            Config {
                distraction: true,
                seed: 36,
                ..handheld()
            },
        ),
        (
            "swaying body",
            Config {
                sway: 2.5,
                seed: 37,
                ..handheld()
            },
        ),
        (
            "hand, small and slow",
            Config {
                swing: 3.0,
                pace: 0.7,
                seed: 38,
                ..handheld()
            },
        ),
        (
            "hand, unrelated",
            Config {
                unrelated: true,
                seed: 39,
                ..handheld()
            },
        ),
        (
            "hand, mouse rests",
            Config {
                mouse_rests: true,
                seed: 40,
                ..handheld()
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
