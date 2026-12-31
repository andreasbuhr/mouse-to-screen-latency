//! Finds the black box in the camera image by its four coloured markers.
//!
//! The two upper markers are magenta, the two lower ones green. The colours
//! make the search robust, and they also tell how the camera is rotated.

use crate::Layout;
use crate::geometry::{Homography, Point, is_clockwise_convex};
use crate::image::{Frame, Plane};

/// Chroma thresholds, tried from strict to tolerant.
const THRESHOLDS: [f32; 4] = [50.0, 32.0, 20.0, 12.0];
/// Blobs kept per colour, strongest first.
const MAX_BLOBS: usize = 8;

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
pub fn find(frame: &Frame, layout: &Layout) -> Option<[Point; 4]> {
    THRESHOLDS.iter().find_map(|&threshold| {
        let magenta = blobs(&frame.chroma, -1.0, threshold);
        let green = blobs(&frame.chroma, 1.0, threshold);
        best_quad(frame, layout, &magenta, &green)
    })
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
        // Markers are compact; stripes and scattered noise are not.
        let bounds = (x1 + 1 - x0) * (y1 + 1 - y0);
        if area >= 4 && area <= max_area && area * 5 >= bounds * 2 {
            found.push(Blob {
                center: Point::new(2.0 * sum_x / sum + 0.5, 2.0 * sum_y / sum + 0.5),
                area: 4.0 * area as f64,
                strength: sum,
            });
        }
    }
    found.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    found.truncate(MAX_BLOBS);
    found
}

fn best_quad(
    frame: &Frame,
    layout: &Layout,
    magenta: &[Blob],
    green: &[Blob],
) -> Option<[Point; 4]> {
    let mut best: Option<(f64, [Point; 4])> = None;
    for (i, a) in magenta.iter().enumerate() {
        for (j, b) in magenta.iter().enumerate() {
            for (k, c) in green.iter().enumerate() {
                for (l, d) in green.iter().enumerate() {
                    if i == j || k == l {
                        continue;
                    }
                    let blobs = [a, b, c, d];
                    if let Some(error) = mismatch(frame, layout, blobs)
                        && best.is_none_or(|(e, _)| error < e)
                    {
                        best = Some((error, blobs.map(|b| b.center)));
                    }
                }
            }
        }
    }
    best.map(|(_, corners)| corners)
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
    let mut error: f64 = 0.0;
    for (blob, &marker) in blobs.iter().zip(&layout.markers) {
        let expected = map.area_scale(marker)? * layout.marker_size * layout.marker_size;
        error = error.max((blob.area / expected).ln().abs());
    }
    // Blur and glare change the visible size, but not by more than this.
    if error > 1.4 {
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
    let dark = inside[inside.len() / 2];
    let mut bright = f32::MAX;
    for corner in corners {
        bright = bright.min(brightness(corner)?);
    }
    (dark < 0.7 * bright).then_some(error)
}
