//! Follows the mouse, or the hand that holds it.
//!
//! Nobody tells the tracker what the mouse looks like. It cuts small patches
//! out of places that move, follows all of them by comparing pictures, and
//! prefers the patch whose movement fits the cursor best.

use std::collections::VecDeque;

use crate::geometry::{Point, contains};
use crate::image::{Frame, Plane};
use crate::lag::{self, Sample};

/// Side of a patch in full resolution pixels.
pub const PATCH: usize = 48;
/// Patches followed at the same time.
const MAX_PATCHES: usize = 10;
/// Similarity below which a patch counts as lost, 1 is a perfect match.
const MIN_SIMILARITY: f32 = 0.55;
/// Mean brightness change that counts as movement.
const MIN_MOTION: f32 = 3.0;

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub t: f64,
    pub at: Point,
}

pub struct Patch {
    pub id: u32,
    templates: [Template; 3],
    /// Upper left corner at full resolution.
    corner: (i32, i32),
    velocity: Point,
    pub similarity: f32,
    born: f64,
    last_seen: f64,
    pub track: VecDeque<Position>,
    score: f64,
}

impl Patch {
    pub fn center(&self) -> Point {
        self.track.back().map_or(Point::default(), |p| p.at)
    }

    pub fn visible(&self, now: f64) -> bool {
        now - self.last_seen < 0.15
    }

    /// Direction in which the patch moves back and forth, and the standard
    /// deviation along it in pixels.
    pub fn movement(&self, since: f64) -> (Point, f64) {
        let (mut n, mut x, mut y, mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for Position { at, .. } in self.track.iter().rev().take_while(|p| p.t >= since) {
            n += 1.0;
            x += at.x;
            y += at.y;
            xx += at.x * at.x;
            xy += at.x * at.y;
            yy += at.y * at.y;
        }
        if n < 3.0 {
            return (Point::new(1.0, 0.0), 0.0);
        }
        let (xx, xy, yy) = (
            xx / n - (x / n).powi(2),
            xy / n - x * y / (n * n),
            yy / n - (y / n).powi(2),
        );
        // Larger eigenvalue of the covariance matrix and its direction.
        let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
        let variance = 0.5 * (xx + yy) + (0.25 * (xx - yy).powi(2) + xy * xy).sqrt();
        (
            Point::new(angle.cos(), angle.sin()),
            variance.max(0.0).sqrt(),
        )
    }

    /// Position along `axis` over time.
    pub fn along(&self, axis: Point, since: f64) -> Vec<Sample> {
        self.track
            .iter()
            .filter(|p| p.t >= since)
            .map(|p| Sample {
                t: p.t,
                x: p.at.x * axis.x + p.at.y * axis.y,
            })
            .collect()
    }

    pub fn born(&self) -> f64 {
        self.born
    }

    fn follow(&mut self, frame: &Frame, t: f64, dt: f64) {
        let lost = t - self.last_seen > 1.5 * dt;
        // Coarse search in the smallest image, around the expected position.
        // After a loss the expectation is worth little, so look further.
        let (guess, reach) = if lost {
            (self.corner, 24)
        } else {
            let step = |v: f64| (v * dt).round() as i32;
            let guess = (
                self.corner.0 + step(self.velocity.x),
                self.corner.1 + step(self.velocity.y),
            );
            (guess, 12)
        };
        let at = (guess.0.div_euclid(4), guess.1.div_euclid(4));
        let Some((at, _)) = self.templates[2].search(&frame.luma[2], at, reach) else {
            return;
        };
        // Then refine in the larger images.
        let Some((at, _)) = self.templates[1].search(&frame.luma[1], (2 * at.0, 2 * at.1), 2)
        else {
            return;
        };
        let guess = (2 * at.0, 2 * at.1);
        let Some((at, similarity)) = self.templates[0].search(&frame.luma[0], guess, 2) else {
            return;
        };
        self.similarity += (similarity - self.similarity) * 0.2;
        if similarity < MIN_SIMILARITY {
            return;
        }
        let fraction = self.templates[0].refine(&frame.luma[0], at, similarity);
        let half = (PATCH as f64 - 1.0) / 2.0;
        let center = Point::new(
            f64::from(at.0) + half + fraction.x,
            f64::from(at.1) + half + fraction.y,
        );
        let elapsed = t - self.last_seen;
        if elapsed < 0.15 {
            let before = self.center();
            self.velocity = Point::new(
                (center.x - before.x) / elapsed,
                (center.y - before.y) / elapsed,
            );
        } else {
            self.velocity = Point::default();
        }
        self.corner = at;
        self.last_seen = t;
        self.track.push_back(Position { t, at: center });

        // Get used to slow changes of the light and to the turning hand.
        if similarity > 0.75 {
            let rate = (dt / 1.5).min(0.1) as f32;
            let round = |v: i32, n: i32| (v + n / 2).div_euclid(n);
            for (level, template) in self.templates.iter_mut().enumerate() {
                let n = 1 << level;
                template.adapt(&frame.luma[level], (round(at.0, n), round(at.1, n)), rate);
            }
        }
    }
}

/// Picture of a patch at one resolution.
struct Template {
    side: usize,
    raw: Vec<f32>,
    /// `raw` with mean 0 and length 1.
    unit: Vec<f32>,
}

impl Template {
    /// `None` if the patch reaches beyond the image or has no structure.
    fn cut(plane: &Plane, corner: (i32, i32), side: usize) -> Option<Self> {
        if !fits(plane, corner, side) {
            return None;
        }
        let (x, y) = (corner.0 as usize, corner.1 as usize);
        let raw: Vec<f32> = (y..y + side)
            .flat_map(|row| plane.row(row)[x..x + side].iter().copied())
            .collect();
        let mut template = Self {
            side,
            unit: vec![0.0; raw.len()],
            raw,
        };
        (template.normalize() > 5.0).then_some(template)
    }

    /// Returns the standard deviation of the brightness.
    fn normalize(&mut self) -> f32 {
        let n = self.raw.len() as f32;
        let mean = self.raw.iter().sum::<f32>() / n;
        let square = self.raw.iter().map(|v| (v - mean).powi(2)).sum::<f32>();
        let scale = 1.0 / square.sqrt().max(1e-3);
        for (u, r) in self.unit.iter_mut().zip(&self.raw) {
            *u = (r - mean) * scale;
        }
        (square / n).sqrt()
    }

    fn adapt(&mut self, plane: &Plane, corner: (i32, i32), rate: f32) {
        if !fits(plane, corner, self.side) {
            return;
        }
        let (x, y) = (corner.0 as usize, corner.1 as usize);
        for (row, line) in self.raw.chunks_exact_mut(self.side).enumerate() {
            for (r, p) in line.iter_mut().zip(&plane.row(y + row)[x..]) {
                *r += rate * (p - *r);
            }
        }
        self.normalize();
    }

    /// Normalised cross-correlation with the image at `corner`, from -1 to 1.
    fn similarity(&self, plane: &Plane, corner: (i32, i32)) -> f32 {
        if !fits(plane, corner, self.side) {
            return -1.0;
        }
        let (x, y) = (corner.0 as usize, corner.1 as usize);
        // Four independent sums, which the compiler turns into SIMD code.
        let (mut dot, mut sum, mut square) = ([0.0_f32; 4], [0.0_f32; 4], [0.0_f32; 4]);
        for (row, line) in self.unit.chunks_exact(self.side).enumerate() {
            let pixels = &plane.row(y + row)[x..x + self.side];
            for (u, p) in line
                .as_chunks::<4>()
                .0
                .iter()
                .zip(pixels.as_chunks::<4>().0)
            {
                for i in 0..4 {
                    dot[i] += u[i] * p[i];
                    sum[i] += p[i];
                    square[i] += p[i] * p[i];
                }
            }
        }
        let [dot, sum, square] = [dot, sum, square].map(|v| v.iter().sum::<f32>());
        let n = (self.side * self.side) as f32;
        let variance = square - sum * sum / n;
        // Without structure in the image there is nothing to recognise.
        if variance < n {
            0.0
        } else {
            dot / variance.sqrt()
        }
    }

    fn search(&self, plane: &Plane, around: (i32, i32), reach: i32) -> Option<((i32, i32), f32)> {
        let mut best = None;
        let mut highest = 0.0;
        for y in around.1 - reach..=around.1 + reach {
            for x in around.0 - reach..=around.0 + reach {
                let similarity = self.similarity(plane, (x, y));
                if similarity > highest {
                    highest = similarity;
                    best = Some(((x, y), similarity));
                }
            }
        }
        best
    }

    /// Position of the peak between the pixels, relative to `corner`.
    fn refine(&self, plane: &Plane, corner: (i32, i32), peak: f32) -> Point {
        let at = |dx, dy| self.similarity(plane, (corner.0 + dx, corner.1 + dy));
        let vertex = |l: f32, r: f32| {
            let bend = l - 2.0 * peak + r;
            if bend < -1e-6 && l > -0.99 && r > -0.99 {
                f64::from(0.5 * (l - r) / bend).clamp(-0.5, 0.5)
            } else {
                0.0
            }
        };
        Point::new(vertex(at(-1, 0), at(1, 0)), vertex(at(0, -1), at(0, 1)))
    }
}

fn fits(plane: &Plane, corner: (i32, i32), side: usize) -> bool {
    corner.0 >= 0
        && corner.1 >= 0
        && corner.0 as usize + side <= plane.w
        && corner.1 as usize + side <= plane.h
}

#[derive(Default)]
pub struct MouseTracker {
    pub patches: Vec<Patch>,
    /// Id of the patch that represents the mouse.
    chosen: Option<u32>,
    next_id: u32,
}

impl MouseTracker {
    pub fn reset(&mut self) {
        self.patches.clear();
        self.chosen = None;
    }

    pub fn chosen(&self) -> Option<&Patch> {
        self.patches.iter().find(|p| Some(p.id) == self.chosen)
    }

    pub fn follow(&mut self, frame: &Frame, t: f64, dt: f64, keep: f64) {
        for patch in &mut self.patches {
            patch.follow(frame, t, dt);
            while patch.track.front().is_some_and(|p| p.t < t - keep) {
                patch.track.pop_front();
            }
        }
        self.patches.retain(|p| t - p.last_seen < 1.0);
    }

    /// Starts a new patch where something moves in the middle one of three
    /// frames. Places inside `screen` do not count, the picture on the screen
    /// moves too.
    pub fn discover(
        &mut self,
        before: &Plane,
        middle: &Frame,
        after: &Plane,
        t: f64,
        screen: &[Point; 4],
    ) {
        if self.patches.len() >= MAX_PATCHES {
            return;
        }
        let now = &middle.luma[2];
        if before.px.len() != now.px.len() || after.px.len() != now.px.len() {
            return;
        }
        // What differs from both neighbours in time is at this very place now.
        // Differences between two frames alone would also show where it was.
        let motion: Vec<f32> = (now.px.iter().zip(&before.px).zip(&after.px))
            .map(|((n, b), a)| (n - b).abs().min((n - a).abs()))
            .collect();
        let taken: Vec<Point> = self
            .patches
            .iter()
            .map(|p| Point::new(p.center().x / 4.0, p.center().y / 4.0))
            .collect();
        let side = PATCH / 4;
        let half = side / 2;
        let mut best = (MIN_MOTION, None);
        for y in (half..(now.h + 1).saturating_sub(half)).step_by(2) {
            for x in (half..(now.w + 1).saturating_sub(half)).step_by(2) {
                let mut sum = 0.0;
                for row in y - 3..y + 3 {
                    sum += motion[row * now.w + x - 3..][..6].iter().sum::<f32>();
                }
                let mean = sum / 36.0;
                if mean <= best.0 {
                    continue;
                }
                let p = Point::new(x as f64, y as f64);
                let full = Point::new(4.0 * p.x, 4.0 * p.y);
                if contains(screen, full) || taken.iter().any(|q| p.distance(*q) < 7.0) {
                    continue;
                }
                best = (mean, Some((x - half, y - half)));
            }
        }
        let Some((x, y)) = best.1 else { return };
        let (x, y) = (x as i32, y as i32);
        let templates = (
            Template::cut(&middle.luma[0], (4 * x, 4 * y), PATCH),
            Template::cut(&middle.luma[1], (2 * x, 2 * y), PATCH / 2),
            Template::cut(&middle.luma[2], (x, y), PATCH / 4),
        );
        if let (Some(full), Some(half), Some(quarter)) = templates {
            let center = |corner: i32| f64::from(4 * corner) + (PATCH as f64 - 1.0) / 2.0;
            self.patches.push(Patch {
                id: self.next_id,
                templates: [full, half, quarter],
                corner: (4 * x, 4 * y),
                velocity: Point::default(),
                similarity: 1.0,
                born: t,
                last_seen: t,
                track: VecDeque::from([Position {
                    t,
                    at: Point::new(center(x), center(y)),
                }]),
                score: 0.0,
            });
            self.next_id = self.next_id.wrapping_add(1);
        }
    }

    /// Drops useless patches and picks the one that represents the mouse.
    /// `right` is the direction in the image that is to the right on the
    /// screen.
    pub fn judge(&mut self, cursor: &[Sample], now: f64, window: f64, right: Point) {
        let recent = now - 2.5;
        let widest = (self.patches.iter())
            .map(|p| p.movement(recent).1)
            .fold(0.0, f64::max);
        let cursor_moves = spread(cursor, recent) > 20.0;
        self.patches.retain(|p| {
            let age = now - p.born;
            let (_, width) = p.movement(recent);
            // Something else moves much more, or only the cursor moves.
            let idle = (widest > 4.0 && width < 0.3 * widest) || (cursor_moves && width < 1.5);
            age < 1.5 || !idle
        });

        for patch in &mut self.patches {
            let start = patch.born.max(now - window);
            patch.score = 0.0;
            if now - start < 2.5 {
                continue;
            }
            let (axis, width) = patch.movement(start);
            let (axis, either_sign) = orient(axis, right);
            let track = patch.along(axis, start);
            let fit = lag::compare(&track, cursor, start, now, either_sign)
                .map_or(0.0, |m| m.correlation.max(0.0));
            // A good fit counts most. A wide movement and a long history make
            // the measurement more precise.
            patch.score = fit.powi(4)
                * f64::from(patch.similarity.max(0.0))
                * (width / widest.max(1.0)).min(1.0).sqrt()
                * (0.6 + 0.4 * (now - start) / window);
        }
        let best = (self.patches.iter()).max_by(|a, b| a.score.total_cmp(&b.score));
        let current = self.chosen().map_or(0.0, |p| p.score);
        // Changing the patch costs history, so it has to be worth it.
        if let Some(best) = best
            && (best.score > 1.25 * current || current == 0.0)
            && best.score > 0.0
        {
            self.chosen = Some(best.id);
        }
        // Before there is a fit, show the liveliest patch.
        if self.chosen().is_none() {
            self.chosen = (self.patches.iter())
                .map(|p| (p.id, p.movement(recent).1))
                .filter(|(_, width)| *width > 3.0)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(id, _)| id);
        }
    }
}

/// Turns `axis` so that it points to the right on the screen. The flag tells
/// that the directions are too different to decide this from the picture.
pub fn orient(axis: Point, right: Point) -> (Point, bool) {
    let dot = axis.x * right.x + axis.y * right.y;
    let axis = if dot < 0.0 {
        Point::new(-axis.x, -axis.y)
    } else {
        axis
    };
    (axis, dot.abs() < 0.35)
}

/// Standard deviation of the samples since `since`; 0 if there are too few.
pub fn spread(samples: &[Sample], since: f64) -> f64 {
    let recent: Vec<f64> = (samples.iter().rev())
        .take_while(|s| s.t >= since)
        .map(|s| s.x)
        .collect();
    if recent.len() < 10 {
        return 0.0;
    }
    let n = recent.len() as f64;
    let mean = recent.iter().sum::<f64>() / n;
    (recent.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt()
}
