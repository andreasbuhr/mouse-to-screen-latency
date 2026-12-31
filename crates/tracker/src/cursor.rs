//! Follows the bright cursor inside the black box.

use crate::geometry::{Homography, Point, Rect};
use crate::image::Plane;

/// The cursor must be this much brighter than the box, on a scale of 0 to 255.
const MIN_CONTRAST: f32 = 24.0;
/// Block size for the coarse search, in pixels.
const BLOCK: usize = 4;

/// Looks at the black box as if the camera were right in front of it. In that
/// view the box stays in place even if the camera moves. Everything that does
/// not change there, such as the instruction text and reflections, is
/// subtracted. The bright spot that is left over is the cursor.
#[derive(Default)]
pub struct CursorTracker {
    w: usize,
    h: usize,
    view: Vec<f32>,
    background: Vec<f32>,
    difference: Vec<f32>,
    blocks: Vec<f32>,
}

impl CursorTracker {
    /// Forgets the background, for example after the page has changed.
    pub fn reset(&mut self) {
        self.background.clear();
    }

    /// Returns the centre of the cursor on the page. `area` is the black box
    /// and `diameter` the size of the cursor on the page.
    pub fn track(
        &mut self,
        luma: &Plane,
        to_image: &Homography,
        area: Rect,
        diameter: f64,
        dt: f64,
    ) -> Option<Point> {
        self.look(luma, to_image, area)?;
        if self.background.is_empty() {
            self.background.clone_from(&self.view);
            return None;
        }
        self.blocks.clear();
        self.blocks.resize((self.w / BLOCK) * (self.h / BLOCK), 0.0);
        self.difference.clear();
        self.difference
            .extend((self.view.iter().zip(&self.background)).map(|(v, b)| (v - b).max(0.0)));
        for (y, row) in self.difference.chunks_exact(self.w).enumerate() {
            let columns = self.w / BLOCK;
            if let Some(blocks) = self.blocks.chunks_exact_mut(columns).nth(y / BLOCK) {
                for (block, values) in blocks.iter_mut().zip(row.as_chunks::<BLOCK>().0) {
                    *block += values.iter().sum::<f32>();
                }
            }
        }

        let scale = area.w / self.w as f64;
        let found = self.locate(diameter / scale);
        self.learn(found, dt);
        found.map(|spot| {
            Point::new(
                area.x + (spot.center.x + 0.5) * scale,
                area.y + (spot.center.y + 0.5) * scale,
            )
        })
    }

    /// Reads the box from the picture, at about the resolution it has there.
    fn look(&mut self, luma: &Plane, to_image: &Homography, area: Rect) -> Option<()> {
        let [a, b, c, d] = to_image.apply_all(area.corners())?;
        let width = (a.distance(b) + c.distance(d)) / 2.0;
        // The size stays the same while the distance changes only a little.
        let ratio = width / self.w.max(1) as f64;
        if !(0.75..1.33).contains(&ratio) {
            self.w = (width.round() as usize).clamp(32, 1280) & !3;
            self.h = ((self.w as f64 * area.h / area.w) as usize).max(8) & !3;
            self.background.clear();
        }
        let scale = area.w / self.w as f64;
        self.view.clear();
        for y in 0..self.h {
            // Along a row, numerator and denominator grow evenly.
            let at = |x: f64| {
                to_image.apply_parts(Point::new(
                    area.x + (x + 0.5) * scale,
                    area.y + (y as f64 + 0.5) * scale,
                ))
            };
            let (first, second) = (at(0.0), at(1.0));
            for x in 0..self.w {
                let [u, v, w] = [0, 1, 2].map(|i| first[i] + x as f64 * (second[i] - first[i]));
                self.view.push(luma.sample((u / w) as f32, (v / w) as f32)?);
            }
        }
        Some(())
    }

    fn locate(&self, diameter: f64) -> Option<Spot> {
        let columns = self.w / BLOCK;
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
        // Reflections in the screen move with the camera, but they are darker.
        let threshold = 0.4 * peak;
        // During one exposure the cursor may move by several diameters, or
        // show up twice. The window is wide enough to catch all of it.
        let reach = 3.0 * diameter + 2.0;
        let mut spot = None;
        for _ in 0..4 {
            let limit = |v: f64, max: usize| v.clamp(0.0, max as f64) as usize;
            let columns = limit(center.x - reach, self.w)..limit(center.x + reach + 1.0, self.w);
            let rows = limit(center.y - reach, self.h)..limit(center.y + reach + 1.0, self.h);
            let (mut sum, mut sum_x, mut sum_y, mut count) = (0.0, 0.0, 0.0, 0_usize);
            for y in rows {
                for x in columns.clone() {
                    let d = self.difference[y * self.w + x];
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
    fn learn(&mut self, cursor: Option<Spot>, dt: f64) {
        let fall = 0.5;
        let rise = (dt / 2.0).min(0.2) as f32;
        // A resting cursor must not fade into the background quickly.
        let rise_at_cursor = (dt / 40.0).min(0.02) as f32;
        for (i, (background, view)) in self.background.iter_mut().zip(&self.view).enumerate() {
            let change = view - *background;
            let rate = if change < 0.0 {
                fall
            } else if cursor
                .is_some_and(|s| change > 0.5 * s.threshold && s.covers(i % self.w, i / self.w))
            {
                rise_at_cursor
            } else {
                rise
            };
            *background += rate * change;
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
