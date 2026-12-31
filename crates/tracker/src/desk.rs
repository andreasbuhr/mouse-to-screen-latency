//! Finds out how the camera moves, by looking at the desk.
//!
//! The camera may be held in a hand. Then everything in its picture moves, and
//! the movement of the mouse is only known relative to the desk. This module
//! compares each picture with an earlier one, the reference, and determines
//! the shift, rotation and change of size that brings both into line. Pixels
//! that do not fit, like those of the moving hand, are ignored.
//!
//! Positions that move with the camera are called image positions. Desk
//! positions do not: a thing that rests on the desk keeps its desk position.
//! They are measured in pixels of the first reference picture.

use crate::geometry::{Point, Similarity, contains};
use crate::image::{Frame, Plane};

/// Brightness change per pixel from which a pixel is worth comparing, for each
/// resolution. Noise is stronger in the larger pictures.
const MIN_GRADIENT: [f32; 4] = [6.0, 3.0, 1.6, 1.0];
/// Resolutions used from coarse to fine, with the number of iterations.
const SCHEDULE: [(usize, usize); 3] = [(3, 6), (2, 4), (1, 3)];
/// Seconds for which a place counts as moving after something moved there.
const MEMORY: f64 = 5.0;
/// Seconds after which a new picture becomes the reference.
const REFERENCE_AGE: f64 = 4.0;
/// Pictures in a row that may fail before starting over.
const MAX_FAILURES: usize = 4;

/// A pixel of the reference picture.
struct Spot {
    /// Position in full resolution pixels.
    x: f32,
    y: f32,
    value: f32,
    /// Brightness change per full resolution pixel.
    gx: f32,
    gy: f32,
}

struct Reference {
    /// Spots with structure for each resolution; the first list stays empty.
    spots: [Vec<Spot>; 4],
    /// The picture at quarter resolution, and how fast it changes there.
    picture: Plane,
    slope: Plane,
    t: f64,
}

/// What came out of the comparison with one picture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    /// The camera movement is known.
    Known,
    /// This picture cannot be used.
    Failed,
    /// Nothing is left to compare with, all earlier desk positions are void.
    Restarted,
}

pub struct Desk {
    reference: Option<Reference>,
    /// From desk positions to the reference picture.
    to_reference: Similarity,
    /// From the reference picture to the newest one, and to the one before.
    to_image: Similarity,
    previous: Similarity,
    gain: f32,
    offset: f32,
    failures: usize,
    /// For each pixel of the reference at quarter resolution the time until
    /// which it counts as moving.
    moving: Vec<f64>,
    /// The last three pictures at quarter resolution, moved into line with the
    /// reference, newest first. NaN outside of a picture.
    aligned: [Vec<f32>; 3],
    aligned_count: usize,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            reference: None,
            to_reference: Similarity::IDENTITY,
            to_image: Similarity::IDENTITY,
            previous: Similarity::IDENTITY,
            gain: 1.0,
            offset: 0.0,
            failures: 0,
            moving: Vec::new(),
            aligned: Default::default(),
            aligned_count: 0,
        }
    }
}

impl Desk {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Maps desk positions to the newest image.
    pub fn to_image(&self) -> Similarity {
        self.to_reference.then(&self.to_image)
    }

    /// Maps desk positions to the image before the newest one.
    pub fn to_previous_image(&self) -> Similarity {
        self.to_reference.then(&self.previous)
    }

    /// How positions in the image changed from the last picture to this one.
    pub fn last_step(&self) -> Similarity {
        self.previous.inverse().then(&self.to_image)
    }

    /// Takes the next picture. `focus` is the place where the desk matters, a
    /// desk position: things at another distance from the camera appear to
    /// move differently. `screen` is the outline of the screen in the image;
    /// what it shows can change at any time.
    pub fn follow(
        &mut self,
        frame: &Frame,
        t: f64,
        focus: Option<Point>,
        screen: Option<&[Point; 4]>,
    ) -> Outcome {
        let Some(reference) = &self.reference else {
            self.renew(frame, t, screen);
            return Outcome::Restarted;
        };
        let focus = focus.map(|p| self.to_reference.apply(p));

        // A hand keeps its speed for a moment. If that guess is bad, start
        // from the last position instead.
        let ahead = self.last_step();
        let guesses = [self.to_image.then(&ahead), self.to_image];
        let found = guesses
            .iter()
            .find_map(|guess| self.align(reference, frame, *guess, focus, t));
        let Some((to_image, gain, offset)) = found else {
            self.failures += 1;
            // The next guess must not build on a stale speed.
            self.previous = self.to_image;
            self.aligned_count = 0;
            if self.failures >= MAX_FAILURES {
                self.reset();
                self.renew(frame, t, screen);
                return Outcome::Restarted;
            }
            return Outcome::Failed;
        };
        self.failures = 0;
        self.previous = self.to_image;
        self.to_image = to_image;
        self.gain = gain;
        self.offset = offset;
        self.look_for_movement(frame, t);
        Outcome::Known
    }

    /// Makes the newest picture the reference if the old one no longer fits
    /// well. Call this only after everything that uses the old one is done.
    pub fn refresh(&mut self, frame: &Frame, t: f64, screen: Option<&[Point; 4]>) {
        let Some(reference) = &self.reference else {
            return;
        };
        let s = self.to_image;
        let middle = Point::new(frame.width() as f64 / 2.0, frame.height() as f64 / 2.0);
        let shift = s.apply(middle).distance(middle);
        let far =
            shift > 0.06 * frame.width() as f64 || (s.a - 1.0).abs() > 0.03 || s.b.abs() > 0.05;
        if self.failures == 0 && (far || t - reference.t > REFERENCE_AGE) {
            self.renew(frame, t, screen);
        }
    }

    fn renew(&mut self, frame: &Frame, t: f64, screen: Option<&[Point; 4]>) {
        let picture = frame.luma[2].clone();
        let (w, h) = (picture.w, picture.h);
        // Take along the knowledge about what moves.
        let old = std::mem::take(&mut self.moving);
        self.moving = vec![0.0; w * h];
        if old.len() == w * h {
            let back = self.to_image.inverse();
            for (i, until) in self.moving.iter_mut().enumerate() {
                let p = back.apply(center((i % w) as f64, (i / w) as f64, 2));
                let (x, y) = ((p.x / 4.0).round(), (p.y / 4.0).round());
                if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
                    *until = old[y as usize * w + x as usize];
                }
            }
        }
        let mut slope = Plane {
            w,
            h,
            px: vec![0.0; w * h],
        };
        for y in 1..h.saturating_sub(1) {
            for x in 1..w - 1 {
                let gx = picture.at(x + 1, y) - picture.at(x - 1, y);
                let gy = picture.at(x, y + 1) - picture.at(x, y - 1);
                slope.px[y * w + x] = 0.5 * gx.abs().max(gy.abs());
            }
        }
        let spots = [0, 1, 2, 3].map(|level| match level {
            0 => Vec::new(),
            _ => spots(&frame.luma[level], level, screen),
        });
        self.reference = Some(Reference {
            spots,
            picture,
            slope,
            t,
        });
        self.to_reference = self.to_reference.then(&self.to_image);
        // The speed carries over: `previous` leads from the new reference to
        // the picture before it.
        self.previous = self.to_image.inverse().then(&self.previous);
        self.to_image = Similarity::IDENTITY;
        self.aligned_count = 0;
    }

    /// Is something moving at this place of the reference picture?
    fn moves(&self, x: f32, y: f32, w: usize, t: f64) -> bool {
        let i = (y / 4.0) as usize * w + (x / 4.0) as usize;
        self.moving.get(i).is_some_and(|until| *until > t)
    }

    /// Improves `guess` until the picture is in line with the reference.
    fn align(
        &self,
        reference: &Reference,
        frame: &Frame,
        guess: Similarity,
        focus: Option<Point>,
        t: f64,
    ) -> Option<(Similarity, f32, f32)> {
        let width = frame.width() as f64;
        // Rotation and size refer to this place, which keeps the numbers small.
        let origin = focus.unwrap_or(Point::new(width / 2.0, frame.height() as f64 / 2.0));
        let (ox, oy) = (origin.x as f32, origin.y as f32);
        let reach = (0.2 * width) as f32;
        let mut current = guess;
        let (mut gain, mut offset) = (self.gain, self.offset);
        let mut quality = 0.0;

        let mut used: Vec<(&Spot, f32)> = Vec::new();
        let mut samples: Vec<Option<f32>> = Vec::new();
        for (level, iterations) in SCHEDULE {
            used.clear();
            for spot in &reference.spots[level] {
                if self.moves(spot.x, spot.y, reference.picture.w, t) {
                    continue;
                }
                // The surroundings count most. Something far away still helps
                // if the desk is plain.
                let weight = if focus.is_some() {
                    let d2 = (spot.x - ox).powi(2) + (spot.y - oy).powi(2);
                    0.02 + (-0.5 * d2 / (reach * reach)).exp()
                } else {
                    1.0
                };
                used.push((spot, weight));
            }
            if used.len() < 40 {
                return None;
            }
            let plane = &frame.luma[level];
            let scale = 1.0 / (1 << level) as f32;
            for _ in 0..iterations {
                let (a, b) = (current.a as f32, current.b as f32);
                let (x0, y0) = (current.x as f32, current.y as f32);
                samples.clear();
                samples.extend(used.iter().map(|(s, _)| {
                    let x = (a * s.x - b * s.y + x0 + 0.5) * scale - 0.5;
                    let y = (b * s.x + a * s.y + y0 + 0.5) * scale - 0.5;
                    plane.sample(x, y)
                }));
                let difference = |spot: &Spot, sample: f32, gain: f32, offset: f32| {
                    sample - gain * spot.value - offset
                };
                let pairs = || used.iter().zip(&samples);
                let cut = cutoff(
                    pairs().filter_map(|((s, _), v)| Some(difference(s, (*v)?, gain, offset))),
                )?;
                let trust = |difference: f32| {
                    let q = difference / cut;
                    if q.abs() < 1.0 {
                        (1.0 - q * q).powi(2)
                    } else {
                        0.0
                    }
                };

                // Cameras adapt their brightness all the time. Comparing the
                // spread of both pictures works even if there is much noise,
                // which a fit would mistake for a lower contrast.
                let (mut n, mut k, mut v, mut kk, mut vv) = (0.0, 0.0, 0.0, 0.0, 0.0);
                let (mut inliers, mut total) = (0.0, 0.0);
                for ((spot, weight), sample) in pairs() {
                    total += weight;
                    let Some(sample) = *sample else { continue };
                    let w = weight * trust(difference(spot, sample, gain, offset));
                    if w > 0.0 {
                        inliers += weight;
                    }
                    n += w;
                    k += w * spot.value;
                    v += w * sample;
                    kk += w * spot.value * spot.value;
                    vv += w * sample * sample;
                }
                quality = f64::from(inliers / total);
                if n <= 0.0 {
                    return None;
                }
                let (k, v) = (k / n, v / n);
                let (spread_k, spread_v) = (kk / n - k * k, vv / n - v * v);
                if spread_k > 1.0 && spread_v > 1.0 {
                    gain = (spread_v / spread_k).sqrt().clamp(0.4, 2.5);
                }
                offset = v - gain * k;

                // Weighted least squares for shift x, shift y, size, rotation.
                let mut m = [[0.0_f64; 5]; 4];
                for ((spot, weight), sample) in pairs() {
                    let Some(sample) = *sample else { continue };
                    let r = difference(spot, sample, gain, offset);
                    let w = f64::from(weight * trust(r));
                    if w == 0.0 {
                        continue;
                    }
                    let (x, y) = (spot.x - ox, spot.y - oy);
                    let row = [
                        gain * spot.gx,
                        gain * spot.gy,
                        gain * (spot.gx * x + spot.gy * y),
                        gain * (spot.gy * x - spot.gx * y),
                    ]
                    .map(f64::from);
                    for i in 0..4 {
                        for j in 0..4 {
                            m[i][j] += w * row[i] * row[j];
                        }
                        m[i][4] += w * row[i] * f64::from(r);
                    }
                }
                let [dx, dy, size, turn] = solve(m)?;
                // The step is relative to `origin`. Undoing it before the
                // current mapping brings the picture into line.
                let step = Similarity {
                    a: 1.0 + size,
                    b: turn,
                    x: dx - size * origin.x + turn * origin.y,
                    y: dy - turn * origin.x - size * origin.y,
                };
                current = step.inverse().then(&current);
            }
        }
        let size = current.a.hypot(current.b);
        let sane = (0.7..1.4).contains(&size);
        (sane && quality > 0.55).then_some((current, gain, offset))
    }

    /// Moves the newest picture into line with the reference and marks the
    /// places where it looks different.
    fn look_for_movement(&mut self, frame: &Frame, t: f64) {
        let Some(reference) = &self.reference else {
            return;
        };
        let (w, h) = (reference.picture.w, reference.picture.h);
        self.aligned.rotate_right(1);
        let newest = &mut self.aligned[0];
        newest.clear();
        let s = self.to_image;
        for y in 0..h {
            for x in 0..w {
                let p = s.apply(center(x as f64, y as f64, 2));
                let value = frame.luma[2].sample(
                    ((p.x + 0.5) / 4.0 - 0.5) as f32,
                    ((p.y + 0.5) / 4.0 - 0.5) as f32,
                );
                let i = y * w + x;
                let normal = value.map(|v| (v - self.offset) / self.gain);
                if let Some(v) = normal {
                    // Edges differ even if the pictures are off by very little.
                    let tolerance = 9.0 + 0.7 * reference.slope.px[i];
                    if (v - reference.picture.px[i]).abs() > tolerance {
                        self.moving[i] = t + MEMORY;
                    }
                }
                newest.push(normal.unwrap_or(f32::NAN));
            }
        }
        self.aligned_count += 1;
    }

    /// How much moved in the picture before the newest one, for each pixel at
    /// quarter resolution. The movement of the camera does not count. `None`
    /// if there are not enough pictures.
    pub fn motion(&self) -> Option<Plane> {
        let reference = self.reference.as_ref()?;
        if self.aligned_count < 3 {
            return None;
        }
        let [after, now, before] = &self.aligned;
        // What differs from both neighbours in time is at this very place now.
        // Differences between two pictures alone would also show where it was.
        let px = (now.iter().zip(before).zip(after))
            .zip(&reference.slope.px)
            .map(|(((n, b), a), slope)| {
                let change = (n - b).abs().min((n - a).abs());
                // Not a number stays out of the comparison and becomes zero.
                (change - 0.3 * slope).max(0.0)
            })
            .collect();
        Some(Plane {
            w: reference.picture.w,
            h: reference.picture.h,
            px,
        })
    }

    /// Maps the reference picture, and with it the result of `motion`, to the
    /// image before the newest one.
    pub fn reference_to_previous_image(&self) -> Similarity {
        self.previous
    }

    /// Maps the reference picture to desk positions.
    pub fn reference_to_desk(&self) -> Similarity {
        self.to_reference.inverse()
    }
}

/// Middle of a pixel of a smaller picture, in full resolution pixels.
fn center(x: f64, y: f64, level: usize) -> Point {
    let n = f64::from(1 << level);
    Point::new((x + 0.5) * n - 0.5, (y + 0.5) * n - 0.5)
}

/// The pixel with the strongest edge in every small square, if it is strong
/// enough.
fn spots(plane: &Plane, level: usize, screen: Option<&[Point; 4]>) -> Vec<Spot> {
    let cell = [8, 4, 2, 1][level];
    let scale = 1.0 / (1 << level) as f32;
    let mut found = Vec::new();
    for top in (1..plane.h.saturating_sub(cell)).step_by(cell) {
        for left in (1..plane.w.saturating_sub(cell)).step_by(cell) {
            let mut best = None;
            let mut strongest = MIN_GRADIENT[level].powi(2);
            for y in top..top + cell {
                for x in left..left + cell {
                    let gx = 0.5 * (plane.at(x + 1, y) - plane.at(x - 1, y));
                    let gy = 0.5 * (plane.at(x, y + 1) - plane.at(x, y - 1));
                    let strength = gx * gx + gy * gy;
                    if strength > strongest {
                        strongest = strength;
                        best = Some((x, y, gx, gy));
                    }
                }
            }
            let Some((x, y, gx, gy)) = best else { continue };
            let p = center(x as f64, y as f64, level);
            if screen.is_some_and(|s| contains(s, p)) {
                continue;
            }
            found.push(Spot {
                x: p.x as f32,
                y: p.y as f32,
                value: plane.at(x, y),
                gx: gx * scale,
                gy: gy * scale,
            });
        }
    }
    found
}

/// Differences above this belong to something else. Derived from the median,
/// which up to half of the pixels cannot spoil.
fn cutoff(differences: impl Iterator<Item = f32>) -> Option<f32> {
    let mut sizes: Vec<f32> = differences.map(f32::abs).collect();
    if sizes.len() < 20 {
        return None;
    }
    let middle = sizes.len() / 2;
    let (_, median, _) = sizes.select_nth_unstable_by(middle, f32::total_cmp);
    Some((4.685 * 1.4826 * *median).max(6.0))
}

/// Solves four linear equations.
fn solve(mut m: [[f64; 5]; 4]) -> Option<[f64; 4]> {
    // Bring the unknowns to a similar size first.
    let scale: [f64; 4] = std::array::from_fn(|i| 1.0 / m[i][i].max(1e-9).sqrt());
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] *= scale[i] * scale[j];
        }
        m[i][4] *= scale[i];
        // Unknowns that the picture says nothing about stay as they are.
        m[i][i] += 1e-6;
    }
    for col in 0..4 {
        let pivot = (col..4).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-9 {
            return None;
        }
        m.swap(col, pivot);
        let row = m[col].map(|v| v / m[col][col]);
        m[col] = row;
        for (i, values) in m.iter_mut().enumerate() {
            if i != col {
                let factor = values[col];
                for (value, r) in values.iter_mut().zip(row) {
                    *value -= factor * r;
                }
            }
        }
    }
    Some(std::array::from_fn(|i| m[i][4] * scale[i]))
}
