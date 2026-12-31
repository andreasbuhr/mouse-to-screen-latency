//! Follows the mouse, or the hand that holds it.
//!
//! Nobody tells the tracker what the mouse looks like. It cuts small patches
//! out of places that move, follows all of them by comparing pictures, and
//! prefers the patch whose movement fits the cursor best.
//!
//! All positions that are kept are desk positions, see `desk`. So the movement
//! of a camera in the hand of the user does not count.

use std::collections::VecDeque;

use crate::desk::Desk;
use crate::geometry::{Point, Rect, contains};
use crate::image::{Frame, Plane};
use crate::lag::{self, Sample};

/// Side of a patch in full resolution pixels.
pub const PATCH: usize = 48;
/// Patches followed at the same time.
const MAX_PATCHES: usize = 10;
/// Similarity below which a patch counts as lost, 1 is a perfect match.
const MIN_SIMILARITY: f32 = 0.55;
/// Score from which the movement of a patch has to do with the cursor.
const MIN_SCORE: f64 = 0.15;
/// Brightness change, on top of the noise, that counts as movement.
const MIN_MOTION: f32 = 1.5;

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub t: f64,
    /// On the desk.
    pub at: Point,
}

pub struct Patch {
    pub id: u32,
    templates: [Template; 3],
    /// Upper left corner in the image, at full resolution.
    corner: (i32, i32),
    /// On the desk, per second.
    velocity: Point,
    pub similarity: f32,
    born: f64,
    last_seen: f64,
    pub track: VecDeque<Position>,
    pub score: f64,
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

    fn follow(&mut self, frame: &Frame, desk: &Desk, t: f64, dt: f64) {
        let lost = t - self.last_seen > 1.5 * dt;
        let to_image = desk.to_image();
        // Coarse search in a small image, around the expected position. After
        // a loss the expectation is worth little, so look further.
        let mut expected = self.center();
        let reach = if lost {
            24
        } else {
            expected.x += self.velocity.x * dt;
            expected.y += self.velocity.y * dt;
            12
        };
        let expected = to_image.apply(expected);
        let half = (PATCH as f64 - 1.0) / 2.0;
        let guess = (
            (expected.x - half).round() as i32,
            (expected.y - half).round() as i32,
        );
        let at = (guess.0.div_euclid(4), guess.1.div_euclid(4));
        let Some((at, _)) = self.templates[2].search(&frame.luma[2], at, reach) else {
            return;
        };
        // Then refine in the larger images.
        let Some((at, coarse)) = self.templates[1].search(&frame.luma[1], (2 * at.0, 2 * at.1), 2)
        else {
            return;
        };
        let guess = (2 * at.0, 2 * at.1);
        let Some((at, similarity)) = self.templates[0].search(&frame.luma[0], guess, 2) else {
            return;
        };
        let fraction = self.templates[0].refine(&frame.luma[0], at, similarity);
        // Noise spoils the comparison of single pixels first. The smaller
        // picture shows whether it is still the same thing.
        let similarity = similarity.max(coarse);
        self.similarity += (similarity - self.similarity) * 0.2;
        if similarity < MIN_SIMILARITY {
            return;
        }
        let center = to_image.inverse().apply(Point::new(
            f64::from(at.0) + half + fraction.x,
            f64::from(at.1) + half + fraction.y,
        ));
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
        (template.normalize() > 4.0).then_some(template)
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

    /// True if the surroundings contain the same picture once more. Along a
    /// straight edge or in a regular pattern it would be a matter of chance
    /// where the patch is found next time.
    fn is_ambiguous(&self, plane: &Plane, corner: (i32, i32)) -> bool {
        (-10..=10_i32).any(|dy| {
            (-10..=10_i32).any(|dx| {
                dx.abs().max(dy.abs()) >= 3
                    && self.similarity(plane, (corner.0 + dx, corner.1 + dy)) > 0.85
            })
        })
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
    /// The part of the desk in which the mouse moves. It stays in place on the
    /// desk and only grows when the mouse leaves it.
    range: Option<Rect>,
    /// Places on the desk where nothing useful was found, and until when to
    /// stay away from them.
    dull: Vec<(Point, f64)>,
}

impl MouseTracker {
    pub fn reset(&mut self) {
        self.patches.clear();
        self.chosen = None;
        self.range = None;
    }

    pub fn range(&self) -> Option<Rect> {
        self.range
    }

    /// Keeps the frame around the places that the mouse has visited.
    fn update_range(&mut self) {
        let Some(patch) = self.chosen() else {
            self.range = None;
            return;
        };
        let around = |points: &mut dyn Iterator<Item = Point>| {
            let start = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            let (x0, y0, x1, y1) = points.fold(start, |(x0, y0, x1, y1), p| {
                (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y))
            });
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        };
        let half = PATCH as f64 / 2.0;
        let visited = around(&mut patch.track.iter().map(|p| p.at)).grow(half);
        let holds = |outer: Rect, inner: Rect| {
            inner.x >= outer.x
                && inner.y >= outer.y
                && inner.x + inner.w <= outer.x + outer.w
                && inner.y + inner.h <= outer.y + outer.h
        };
        let margin = 0.5 * half;
        // Far too large, for example after the mouse was put somewhere else.
        let loose = |r: Rect| r.w * r.h > 4.0 * (visited.w + half) * (visited.h + half);
        self.range = Some(match self.range {
            Some(old) if holds(old, visited) && !loose(old) => old,
            Some(old) if !loose(old) => {
                let both = [old, visited.grow(margin)];
                around(&mut both.iter().flat_map(|r| r.corners()))
            }
            _ => visited.grow(margin),
        });
    }

    pub fn chosen(&self) -> Option<&Patch> {
        self.patches.iter().find(|p| Some(p.id) == self.chosen)
    }

    pub fn follow(&mut self, frame: &Frame, desk: &Desk, t: f64, dt: f64, keep: f64) {
        for patch in &mut self.patches {
            patch.follow(frame, desk, t, dt);
            while patch.track.front().is_some_and(|p| p.t < t - keep) {
                patch.track.pop_front();
            }
        }
        self.patches.retain(|p| t - p.last_seen < 1.0);
        self.update_range();
    }

    /// Starts a new patch where something moves relative to the desk.
    /// `previous` is the picture before the newest one, and `t` its time.
    /// Places inside `screen` do not count, the picture on the screen moves
    /// too.
    pub fn discover(&mut self, previous: &Frame, desk: &Desk, t: f64, screen: &[Point; 4]) {
        if self.patches.len() >= MAX_PATCHES {
            return;
        }
        let Some(motion) = desk.motion() else { return };
        let to_image = desk.reference_to_previous_image();
        let to_desk = desk.reference_to_desk();
        self.dull.retain(|(_, until)| *until > t);
        let taken: Vec<Point> = (self.patches.iter().map(Patch::center))
            .chain(self.dull.iter().map(|(p, _)| *p))
            .collect();
        let half = PATCH / 4 / 2;
        let mut places = Vec::new();
        for y in (half..(motion.h + 1).saturating_sub(half)).step_by(2) {
            for x in (half..(motion.w + 1).saturating_sub(half)).step_by(2) {
                let mut sum = 0.0;
                for row in y - 3..y + 3 {
                    sum += motion.row(row)[x - 3..][..6].iter().sum::<f32>();
                }
                let place = Point::new(4.0 * x as f64 - 0.5, 4.0 * y as f64 - 0.5);
                places.push((sum / 36.0, place));
            }
        }
        if places.is_empty() {
            return;
        }
        // Most of the picture stands still, so the median shows the noise.
        let middle = places.len() / 2;
        let (_, median, _) = places.select_nth_unstable_by(middle, |a, b| a.0.total_cmp(&b.0));
        let threshold = MIN_MOTION + 1.5 * median.0;
        places.retain(|(mean, _)| *mean > threshold);
        places.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut tries = 0;
        for (_, place) in places {
            let image = to_image.apply(place);
            let at = to_desk.apply(place);
            if contains(screen, image) || taken.iter().any(|q| at.distance(*q) < 28.0) {
                continue;
            }
            if self.start_patch(previous, desk, t, image) {
                return;
            }
            // Something moves here, but it is nothing that can be followed.
            self.dull.push((at, t + 3.0));
            tries += 1;
            if tries == 5 {
                return;
            }
        }
    }

    /// Cuts a patch out of the picture around `middle`. Returns false if it
    /// would be of no use.
    fn start_patch(&mut self, picture: &Frame, desk: &Desk, t: f64, middle: Point) -> bool {
        let half = (PATCH / 8) as i32;
        let corner = |v: f64| ((v + 0.5) / 4.0).round() as i32 - half;
        let (x, y) = (corner(middle.x), corner(middle.y));
        let templates = (
            Template::cut(&picture.luma[0], (4 * x, 4 * y), PATCH),
            Template::cut(&picture.luma[1], (2 * x, 2 * y), PATCH / 2),
            Template::cut(&picture.luma[2], (x, y), PATCH / 4),
        );
        let (Some(full), Some(half), Some(quarter)) = templates else {
            return false;
        };
        if quarter.is_ambiguous(&picture.luma[2], (x, y)) {
            return false;
        }
        let center = |corner: i32| f64::from(4 * corner) + (PATCH as f64 - 1.0) / 2.0;
        let at = Point::new(center(x), center(y));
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
                at: desk.to_previous_image().inverse().apply(at),
            }]),
            score: 0.0,
        });
        self.next_id = self.next_id.wrapping_add(1);
        true
    }

    /// Drops useless patches and picks the one that represents the mouse.
    /// `right` is the direction on the desk that is to the right on the
    /// screen.
    pub fn judge(&mut self, cursor: &[Sample], now: f64, window: f64, right: Point) {
        let recent = now - 2.5;
        for patch in &mut self.patches {
            let start = patch.born.max(now - window);
            patch.score = 0.0;
            if now - start < 2.5 {
                continue;
            }
            let (axis, _) = patch.movement(start);
            let (axis, either_sign) = orient(axis, right);
            let track = patch.along(axis, start);
            let fit = lag::compare(&track, cursor, start, now, either_sign)
                .map_or(0.0, |m| m.correlation.max(0.0));
            // A good fit counts most. A long history makes the measurement
            // more precise.
            patch.score = fit.powi(4)
                * f64::from(patch.similarity.max(0.0))
                * (0.6 + 0.4 * (now - start) / window);
        }
        // Wide movements are measured more precisely than small ones.
        let widest = |patches: &[Patch], min_score: f64| {
            (patches.iter())
                .filter(|p| p.score >= min_score)
                .map(|p| p.movement(recent).1)
                .fold(0.0, f64::max)
        };
        let fitting = widest(&self.patches, MIN_SCORE);
        for patch in &mut self.patches {
            patch.score *= (patch.movement(recent).1 / fitting.max(1.0))
                .min(1.0)
                .sqrt();
        }

        // Make room for new patches.
        let overall = widest(&self.patches, 0.0);
        let cursor_moves = spread(cursor, recent) > 20.0;
        self.patches.retain(|p| {
            let width = p.movement(recent).1;
            // Something else moves much more, or only the cursor moves.
            let idle = (overall > 4.0 && width < 0.3 * overall) || (cursor_moves && width < 1.5);
            let keep = now - p.born < 1.5 || p.score > MIN_SCORE || !idle;
            if !keep {
                self.dull.push((p.center(), now + 3.0));
            }
            keep
        });

        let best = (self.patches.iter()).max_by(|a, b| a.score.total_cmp(&b.score));
        let current = self.chosen().map_or(0.0, |p| p.score);
        // Changing the patch costs history, so it has to be worth it.
        if let Some(best) = best
            && best.score > 1.25 * current
            && best.score > MIN_SCORE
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
