//! Finds the black box in the camera image by its four coloured markers.
//!
//! The two upper markers are magenta, the two lower ones green. The colours
//! make the search robust, and they also tell how the camera is rotated.
//!
//! In a dim room a webcam overexposes the screen, and bright colours turn
//! almost white. `Light` therefore asks the page for darker markers as long as
//! they are not found.

use crate::Layout;
use crate::geometry::{Homography, Point, is_clockwise_convex};
use crate::image::{Frame, Plane};

/// Chroma thresholds, tried from strict to tolerant.
const THRESHOLDS: [f32; 4] = [50.0, 32.0, 20.0, 12.0];
/// Blobs kept per colour, most noticeable first.
const MAX_BLOBS: usize = 12;

/// Brightness of the markers on the page, as a factor for the colour values.
const LEVELS: [f64; 3] = [0.62, 0.36, 1.0];
/// Colour strength with which the search for a better brightness ends.
const GOOD_COLOR: f64 = 60.0;

/// Chooses how bright the markers have to be. It tries the levels one after
/// the other until the colours in the picture are strong, and otherwise takes
/// the best one.
#[derive(Default)]
pub struct Light {
    level: usize,
    changed: f64,
    /// Sum of the colour strengths since the last change, and their number.
    sum: f64,
    count: usize,
    results: [Option<f64>; LEVELS.len()],
    settled: bool,
    /// Share of the last pictures in which the markers were found.
    share: f64,
}

impl Light {
    pub fn level(&self) -> f64 {
        LEVELS[self.level]
    }

    fn change(&mut self, level: usize, t: f64) {
        self.level = level;
        self.changed = t;
        (self.sum, self.count) = (0.0, 0);
    }

    /// Call this once for every picture, with the colour strength of the
    /// markers or 0 if they were not found.
    pub fn update(&mut self, color: f64, t: f64, dt: f64) {
        let found = f64::from(u8::from(color > 0.0));
        self.share += (dt / 0.7).min(1.0) * (found - self.share);
        if self.settled {
            if self.share < 0.4 && t - self.changed > 2.0 {
                // Something has changed, start over with the next level.
                self.settled = false;
                self.results = Default::default();
                self.change((self.level + 1) % LEVELS.len(), t);
            }
            return;
        }
        if !(0.0..5.0).contains(&(t - self.changed)) {
            self.change(self.level, t);
        }
        // New light needs a moment to arrive in the picture.
        if t - self.changed < 0.4 {
            return;
        }
        self.sum += color;
        self.count += 1;
        if t - self.changed < 1.2 {
            return;
        }
        let mean = self.sum / self.count as f64;
        self.results[self.level] = Some(mean);
        if mean > GOOD_COLOR {
            self.settled = true;
        } else if let Some(next) = (1..LEVELS.len())
            .map(|i| (self.level + i) % LEVELS.len())
            .find(|&i| self.results[i].is_none())
        {
            self.change(next, t);
        } else {
            let strength = |i: &usize| self.results[*i].unwrap_or(0.0);
            let best = (0..LEVELS.len())
                .max_by(|a, b| strength(a).total_cmp(&strength(b)))
                .unwrap_or(0);
            self.settled = strength(&best) > 0.0;
            self.results = Default::default();
            self.change(best, t);
        }
    }
}

/// How strong the colours of the markers are in the picture, taking the
/// weakest one.
pub fn color_strength(frame: &Frame, corners: &[Point; 4]) -> f64 {
    let strength = corners.iter().zip([-1.0, -1.0, 1.0, 1.0]).map(|(p, sign)| {
        let at = frame
            .chroma
            .sample((p.x / 2.0 - 0.25) as f32, (p.y / 2.0 - 0.25) as f32);
        f64::from(at.unwrap_or(0.0)) * sign
    });
    strength.fold(f64::MAX, f64::min).max(0.01)
}

#[derive(Clone, Debug)]
pub struct Found {
    pub corners: [Point; 4],
    /// How little it looks like the markers of the page, 0 for perfect.
    pub error: f64,
}

#[derive(Clone, Copy, Debug)]
struct Blob {
    /// In full resolution pixels.
    center: Point,
    /// In full resolution pixels.
    area: f64,
    /// Sum of the chroma values.
    strength: f64,
}

/// The marker centres in the image: top left, top right, bottom right and
/// bottom left, as seen by somebody in front of the screen.
///
/// `usual` is the index of the threshold that worked last time. Keeping it
/// saves time, and the centres do not jump between two thresholds. `last` are
/// the previous centres. A camera cannot jump, so the new ones are close.
pub fn find(
    frame: &Frame,
    layout: &Layout,
    usual: &mut usize,
    last: Option<&[Point; 4]>,
) -> Option<Found> {
    let mut order: Vec<usize> = (0..THRESHOLDS.len()).collect();
    order.swap(0, *usual);
    let blobs: Vec<_> = order
        .iter()
        .map(|&i| {
            let threshold = THRESHOLDS[i];
            let magenta = blobs(&frame.chroma, -1.0, threshold);
            let green = blobs(&frame.chroma, 1.0, threshold);
            (i, magenta, green)
        })
        .collect();
    let reach = 0.06 * frame.width().max(frame.height()) as f64;
    for near in [last.map(|l| (l, reach)), None] {
        if near.is_none() && last.is_some() {
            // Better no result for one picture than a wrong one.
            return None;
        }
        for (i, magenta, green) in &blobs {
            if let Some(found) = best_quad(frame, layout, magenta, green, near) {
                if near.is_some() || last.is_none() {
                    *usual = *i;
                }
                return Some(found);
            }
        }
    }
    None
}

fn blobs(chroma: &Plane, sign: f32, threshold: f32) -> Vec<Blob> {
    let (w, h) = (chroma.w, chroma.h);
    let max_area = w * h / 20;
    let mut seen = vec![false; w * h];
    let mut stack = Vec::new();
    let mut found = Vec::new();
    for start in 0..w * h {
        if seen[start] || chroma.px[start] * sign < threshold {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut area, mut sum, mut sum_x, mut sum_y) = (0_usize, 0.0, 0.0, 0.0);
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let weight = f64::from(chroma.px[i] * sign);
            area += 1;
            sum += weight;
            sum_x += weight * x as f64;
            sum_y += weight * y as f64;
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            let mut visit = |j: usize| {
                if !seen[j] && chroma.px[j] * sign >= threshold {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        // Markers are compact; stripes and scattered noise are not. The centre
        // of a marker that is cut off by the edge of the picture is unknown.
        let bounds = (x1 + 1 - x0) * (y1 + 1 - y0);
        let complete = x0 > 0 && y0 > 0 && x1 + 1 < w && y1 + 1 < h;
        if complete && area >= 4 && area <= max_area && area * 9 >= bounds * 4 {
            found.push(Blob {
                center: Point::new(2.0 * sum_x / sum + 0.5, 2.0 * sum_y / sum + 0.5),
                area: 4.0 * area as f64,
                strength: sum,
            });
        }
    }
    // Strong colour counts more than size: patterns and coloured light make
    // large blobs with pale colours.
    let notice = |b: &Blob| b.strength / b.area.sqrt();
    found.sort_by(|a, b| notice(b).total_cmp(&notice(a)));
    found.truncate(MAX_BLOBS);
    found
}

fn best_quad(
    frame: &Frame,
    layout: &Layout,
    magenta: &[Blob],
    green: &[Blob],
    near: Option<(&[Point; 4], f64)>,
) -> Option<Found> {
    // The blobs that can be marker number i.
    let candidates = |blobs: &[Blob], i: usize| -> Vec<Blob> {
        blobs
            .iter()
            .filter(|b| near.is_none_or(|(last, reach)| last[i].distance(b.center) < reach))
            .copied()
            .collect()
    };
    let choices = [
        candidates(magenta, 0),
        candidates(magenta, 1),
        candidates(green, 2),
        candidates(green, 3),
    ];
    let mut best: Option<Found> = None;
    for a in &choices[0] {
        for b in &choices[1] {
            for c in &choices[2] {
                for d in &choices[3] {
                    if let Some(error) = mismatch(frame, layout, [a, b, c, d])
                        && best.as_ref().is_none_or(|b| error < b.error)
                    {
                        best = Some(Found {
                            corners: [a, b, c, d].map(|b| b.center),
                            error,
                        });
                    }
                }
            }
        }
    }
    best
}

/// How far the four blobs are from looking like the markers of the page.
/// `None` if they cannot be the markers.
fn mismatch(frame: &Frame, layout: &Layout, blobs: [&Blob; 4]) -> Option<f64> {
    let corners = blobs.map(|b| b.center);
    if !is_clockwise_convex(&corners) {
        return None;
    }
    // The four positions fix the mapping from the page to the image, and that
    // mapping predicts how large each marker must appear.
    let map = Homography::from_points(&layout.markers, &corners)?;
    // Nobody holds the camera upside down.
    let down = corners[2].y + corners[3].y - corners[0].y - corners[1].y;
    let across = corners[1].x + corners[2].x - corners[0].x - corners[3].x;
    let width = corners[0].distance(corners[1]);
    if (down < 0.0 && across < 0.0) || width < 0.15 * frame.width().max(frame.height()) as f64 {
        return None;
    }
    let distortion = map.distortion(frame.width() as f64, frame.height() as f64)?;
    // Markers of the same colour look alike.
    let alike = |a: &Blob, b: &Blob| {
        let ratio = (a.strength / a.area) / (b.strength / b.area);
        (0.33..3.0).contains(&ratio)
    };
    if !alike(blobs[0], blobs[1]) || !alike(blobs[2], blobs[3]) {
        return None;
    }
    let mut error: f64 = 0.0;
    for (blob, &marker) in blobs.iter().zip(&layout.markers) {
        // Blur adds a rim, which matters if the marker is small.
        let side = map.area_scale(marker)?.sqrt() * layout.marker_size + 1.5;
        error = error.max((blob.area / (side * side)).ln().abs());
    }
    // Blur and glare change the visible size, but not by more than this.
    if error > 0.9 {
        return None;
    }
    // Between the markers there must be a black box.
    let luma = &frame.luma[0];
    let brightness = |p: Point| {
        let (x, y) = (p.x.round(), p.y.round());
        (x >= 0.0 && y >= 0.0 && (x as usize) < luma.w && (y as usize) < luma.h)
            .then(|| luma.at(x as usize, y as usize))
    };
    let area = layout.area;
    let mut inside = Vec::with_capacity(45);
    for row in 1..6 {
        for col in 1..10 {
            let p = Point::new(
                area.x + area.w * f64::from(col) / 10.0,
                area.y + area.h * f64::from(row) / 6.0,
            );
            inside.push(brightness(map.apply(p)?)?);
        }
    }
    inside.sort_by(f32::total_cmp);
    // Text and the cursor cover only a small part of it.
    let dark = inside[inside.len() * 3 / 4];
    let mut bright = f32::MAX;
    for corner in corners {
        bright = bright.min(brightness(corner)?);
    }
    (dark < 0.7 * bright).then_some(error + 3.0 * distortion + f64::from(dark / bright))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether four points in a 960x540 picture could be the markers of a page
    /// on a laptop with 1440 pixels in width.
    fn plausible(corners: [(f64, f64); 4]) -> bool {
        let page = crate::geometry::Rect::new(33.0, 80.0, 1374.0, 200.0).corners();
        let image = corners.map(|(x, y)| Point::new(x, y));
        Homography::from_points(&page, &image).is_some_and(|m| m.distortion(960.0, 540.0).is_some())
    }

    #[test]
    fn tells_a_screen_from_icons() {
        // Measured in a photo in which the page mistook icons for markers.
        assert!(plausible([
            (137.0, 118.0),
            (690.0, 188.0),
            (679.0, 251.0),
            (140.0, 199.0)
        ]));
        assert!(!plausible([
            (289.0, 76.0),
            (590.0, 88.0),
            (690.0, 190.0),
            (140.0, 199.0)
        ]));
        // A thin sliver, from two squares that broke up into coloured parts.
        assert!(!plausible([
            (220.0, 110.0),
            (893.0, 125.0),
            (907.0, 138.0),
            (210.0, 122.0)
        ]));
        // Icons in the opposite order, which means a camera upside down.
        assert!(!plausible([
            (690.0, 190.0),
            (140.0, 199.0),
            (289.0, 76.0),
            (590.0, 88.0)
        ]));
    }
}
