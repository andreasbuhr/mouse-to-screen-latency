//! Follows the bright cursor inside the black box.

use crate::geometry::Point;
use crate::image::Plane;

/// The cursor must be this much brighter than the box, on a scale of 0 to 255.
const MIN_CONTRAST: f32 = 24.0;
/// Block size for the coarse search, in pixels.
const BLOCK: usize = 4;

/// Subtracts everything in the box that stays put, such as the instruction
/// text and reflections. The bright spot that is left over is the cursor.
#[derive(Default)]
pub struct CursorTracker {
    background: Vec<f32>,
    difference: Vec<f32>,
    blocks: Vec<f32>,
    width: usize,
    started: bool,
}

impl CursorTracker {
    /// Forgets the background, for example after the camera was moved.
    pub fn reset(&mut self) {
        self.started = false;
    }

    /// Returns the centre of the cursor in the image. `area` is the black box
    /// and `diameter` the expected size of the cursor, both in image pixels.
    pub fn track(
        &mut self,
        luma: &Plane,
        area: &[Point; 4],
        diameter: f64,
        dt: f64,
    ) -> Option<Point> {
        let (w, h) = (luma.w, luma.h);
        if !self.started || self.background.len() != w * h {
            self.background.clone_from(&luma.px);
            self.difference = vec![0.0; w * h];
            self.width = w;
            self.started = true;
            return None;
        }
        self.blocks.clear();
        self.blocks.resize((w / BLOCK) * (h / BLOCK), 0.0);

        let spans = Spans::new(area, w, h);
        for (y, x0, x1) in spans.iter() {
            let range = y * w + x0..y * w + x1;
            let background = &self.background[range.clone()];
            let difference = &mut self.difference[range.clone()];
            for ((d, b), l) in difference.iter_mut().zip(background).zip(&luma.px[range]) {
                *d = (l - b).max(0.0);
            }
            if y / BLOCK < h / BLOCK {
                let blocks = &mut self.blocks[y / BLOCK * (w / BLOCK)..][..w / BLOCK];
                for (x, d) in (x0..x1).zip(difference.iter()) {
                    if let Some(block) = blocks.get_mut(x / BLOCK) {
                        *block += d;
                    }
                }
            }
        }

        let found = self.locate(&spans, diameter, h);
        self.learn(luma, &spans, found, dt);
        found.map(|spot| spot.center)
    }

    fn locate(&self, spans: &Spans, diameter: f64, h: usize) -> Option<Spot> {
        let columns = self.width / BLOCK;
        let (seed, _) = self
            .blocks
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        let mut center = Point::new(
            (seed % columns * BLOCK) as f64 + 1.5,
            (seed / columns * BLOCK) as f64 + 1.5,
        );
        // Brightness of the spot: the mean of the brightest block. A single
        // noisy pixel cannot raise it.
        let peak = self.blocks[seed] / (BLOCK * BLOCK) as f32;
        if peak < MIN_CONTRAST {
            return None;
        }
        let threshold = 0.3 * peak;
        // During one exposure the cursor may move by several diameters, or
        // show up twice. The window is wide enough to catch all of it.
        let reach = 3.0 * diameter + 2.0;
        let mut spot = None;
        for _ in 0..4 {
            let window = Window::around(center, reach, self.width, h);
            let (mut sum, mut sum_x, mut sum_y, mut count) = (0.0, 0.0, 0.0, 0_usize);
            for (y, x0, x1) in spans.iter() {
                if y < window.y0 || y >= window.y1 {
                    continue;
                }
                for x in x0.max(window.x0)..x1.min(window.x1) {
                    let d = self.difference[y * self.width + x];
                    if d > threshold {
                        let weight = f64::from(d - threshold);
                        sum += weight;
                        sum_x += weight * x as f64;
                        sum_y += weight * y as f64;
                        count += 1;
                    }
                }
            }
            if sum <= 0.0 {
                return None;
            }
            let next = Point::new(sum_x / sum, sum_y / sum);
            let moved = next.distance(center);
            center = next;
            spot = Some(Spot {
                center,
                reach,
                threshold,
                count,
            });
            if moved < 0.05 {
                break;
            }
        }
        let expected = 0.785 * diameter * diameter;
        spot.filter(|s| {
            s.count as f64 > 0.1 * expected && (s.count as f64) < 12.0 * expected + 40.0
        })
    }

    /// Lets the background follow slow changes. It drops at once and rises
    /// slowly, so the moving cursor leaves no trace in it.
    fn learn(&mut self, luma: &Plane, spans: &Spans, cursor: Option<Spot>, dt: f64) {
        let fall = 0.5;
        let rise = (dt / 2.0).min(0.2) as f32;
        // A resting cursor must not fade into the background quickly.
        let rise_at_cursor = (dt / 40.0).min(0.02) as f32;
        for (y, x0, x1) in spans.iter() {
            for x in x0..x1 {
                let i = y * self.width + x;
                let change = luma.px[i] - self.background[i];
                let rate = if change < 0.0 {
                    fall
                } else if cursor.is_some_and(|s| s.covers(x, y) && change > 0.5 * s.threshold) {
                    rise_at_cursor
                } else {
                    rise
                };
                self.background[i] += rate * change;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Spot {
    center: Point,
    reach: f64,
    threshold: f32,
    count: usize,
}

impl Spot {
    fn covers(&self, x: usize, y: usize) -> bool {
        (x as f64 - self.center.x).abs() <= self.reach
            && (y as f64 - self.center.y).abs() <= self.reach
    }
}

struct Window {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

impl Window {
    fn around(center: Point, reach: f64, w: usize, h: usize) -> Self {
        let clamp = |v: f64, max: usize| v.clamp(0.0, max as f64) as usize;
        Self {
            x0: clamp(center.x - reach, w),
            x1: clamp(center.x + reach + 1.0, w),
            y0: clamp(center.y - reach, h),
            y1: clamp(center.y + reach + 1.0, h),
        }
    }
}

/// The pixels inside a convex quadrilateral, row by row.
struct Spans(Vec<(usize, usize, usize)>);

impl Spans {
    fn new(polygon: &[Point; 4], w: usize, h: usize) -> Self {
        let top = polygon.iter().fold(f64::MAX, |m, p| m.min(p.y)).max(0.0);
        let bottom = polygon
            .iter()
            .fold(f64::MIN, |m, p| m.max(p.y))
            .min(h as f64 - 1.0);
        let mut rows = Vec::new();
        for y in top.ceil() as usize..(bottom.floor() + 1.0).max(0.0) as usize {
            let (mut left, mut right) = (f64::MAX, f64::MIN);
            for i in 0..4 {
                let (a, b) = (polygon[i], polygon[(i + 1) % 4]);
                let s = (y as f64 - a.y) / (b.y - a.y);
                if (0.0..=1.0).contains(&s) {
                    let x = a.x + s * (b.x - a.x);
                    left = left.min(x);
                    right = right.max(x);
                }
            }
            let x0 = left.max(0.0).ceil() as usize;
            let x1 = (right.min(w as f64 - 1.0).floor() + 1.0).max(0.0) as usize;
            if x0 < x1 {
                rows.push((y, x0, x1));
            }
        }
        Self(rows)
    }

    fn iter(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.0.iter().copied()
    }
}
