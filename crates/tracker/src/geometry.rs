//! Points, polygons and the mapping between the page and the camera image.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }

    pub fn lerp(self, other: Self, s: f64) -> Self {
        Self::new(
            self.x + (other.x - self.x) * s,
            self.y + (other.y - self.y) * s,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// Corners in the order used everywhere in this crate:
    /// top left, top right, bottom right, bottom left.
    pub fn corners(self) -> [Point; 4] {
        [
            Point::new(self.x, self.y),
            Point::new(self.x + self.w, self.y),
            Point::new(self.x + self.w, self.y + self.h),
            Point::new(self.x, self.y + self.h),
        ]
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Moves every side outwards by `d`; a negative `d` shrinks the rectangle.
    pub fn grow(self, d: f64) -> Self {
        Self::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
}

/// Twice the signed area of the triangle abc. Positive when a, b, c run
/// clockwise in an image, where y points down.
pub fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

/// True for a convex quadrilateral whose corners run clockwise in the image.
pub fn is_clockwise_convex(q: &[Point; 4]) -> bool {
    (0..4).all(|i| cross(q[i], q[(i + 1) % 4], q[(i + 2) % 4]) > 0.0)
}

/// Works for convex polygons whose corners run clockwise in the image.
pub fn contains(polygon: &[Point], p: Point) -> bool {
    (0..polygon.len()).all(|i| cross(polygon[i], polygon[(i + 1) % polygon.len()], p) >= 0.0)
}

/// Projective mapping from one plane to another, here from page coordinates
/// (CSS pixels) to the camera image and back.
#[derive(Clone, Copy, Debug)]
pub struct Homography([f64; 9]);

impl Homography {
    /// The mapping that takes `from[i]` to `to[i]`.
    pub fn from_points(from: &[Point; 4], to: &[Point; 4]) -> Option<Self> {
        // Eight linear equations for the eight unknowns h0..h7, with h8 = 1.
        let mut m = [[0.0; 9]; 8];
        for i in 0..4 {
            let (a, b) = (from[i], to[i]);
            m[2 * i] = [a.x, a.y, 1.0, 0.0, 0.0, 0.0, -a.x * b.x, -a.y * b.x, b.x];
            m[2 * i + 1] = [0.0, 0.0, 0.0, a.x, a.y, 1.0, -a.x * b.y, -a.y * b.y, b.y];
        }
        // Gauss-Jordan elimination with row pivoting.
        for col in 0..8 {
            let pivot = (col..8).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
            if m[pivot][col].abs() < 1e-12 {
                return None;
            }
            m.swap(col, pivot);
            let pivot_row = m[col].map(|v| v / m[col][col]);
            m[col] = pivot_row;
            for (row, values) in m.iter_mut().enumerate() {
                if row != col {
                    let factor = values[col];
                    for (value, p) in values.iter_mut().zip(pivot_row) {
                        *value -= factor * p;
                    }
                }
            }
        }
        let mut h = [1.0; 9];
        for (value, row) in h.iter_mut().zip(&m) {
            *value = row[8];
        }
        // The equations fix the matrix up to a factor. Choose its sign such
        // that the four points are in front of the camera.
        if h[6] * from[0].x + h[7] * from[0].y + h[8] < 0.0 {
            h = h.map(|v| -v);
        }
        Some(Self(h))
    }

    /// `None` for points behind the camera.
    pub fn apply(&self, p: Point) -> Option<Point> {
        let [x, y, w] = self.apply_parts(p);
        (w > 1e-9).then(|| Point::new(x / w, y / w))
    }

    /// The result as numerators for x and y and their common denominator.
    /// Each of them is linear in the position.
    pub fn apply_parts(&self, p: Point) -> [f64; 3] {
        let h = &self.0;
        [0, 3, 6].map(|i| h[i] * p.x + h[i + 1] * p.y + h[i + 2])
    }

    pub fn apply_all<const N: usize>(&self, points: [Point; N]) -> Option<[Point; N]> {
        let mut result = points;
        for p in &mut result {
            *p = self.apply(*p)?;
        }
        Some(result)
    }

    /// Could this be a flat page seen by a real camera? Four arbitrary points
    /// nearly always need a page with skewed corners or wrong proportions, or
    /// an impossible lens. Returns how large that contradiction is, 0 for
    /// none, or `None` if it is hopeless. `w` and `h` are the image size.
    pub fn distortion(&self, w: f64, h: f64) -> Option<f64> {
        let m = &self.0;
        // The images of the page axes, relative to the middle of the picture.
        let axis = |i: usize| {
            let z = m[6 + i];
            (m[i] - w / 2.0 * z, m[3 + i] - h / 2.0 * z, z)
        };
        let ((ax, ay, az), (bx, by, bz)) = (axis(0), axis(1));
        // The focal length is not known, but webcams do not differ that much:
        // the angle of view is between 90 and 40 degrees.
        (0..8)
            .filter_map(|i| {
                let f = 0.5 * w.max(h) * 1.15_f64.powi(i);
                let (a, b) = ((ax / f, ay / f, az), (bx / f, by / f, bz));
                let length = |v: (f64, f64, f64)| (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt();
                let (la, lb) = (length(a), length(b));
                let angle = (a.0 * b.0 + a.1 * b.1 + a.2 * b.2) / (la * lb);
                // How directly the camera looks at the page, 1 for straight on.
                let facing = (a.0 * b.1 - a.1 * b.0).abs() / (la * lb);
                (facing > 0.3).then_some((la / lb).ln().abs() + angle.abs())
            })
            .min_by(f64::total_cmp)
            .filter(|d| *d < 0.3)
    }

    /// Image area covered by one unit of area around `p`.
    pub fn area_scale(&self, p: Point) -> Option<f64> {
        let o = self.apply(p)?;
        let x = self.apply(Point::new(p.x + 1.0, p.y))?;
        let y = self.apply(Point::new(p.x, p.y + 1.0))?;
        Some(cross(o, x, y).abs())
    }
}

/// Shift, rotation and change of size:
/// x' = a x - b y + x0, y' = b x + a y + y0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity {
    pub a: f64,
    pub b: f64,
    pub x: f64,
    pub y: f64,
}

impl Similarity {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        x: 0.0,
        y: 0.0,
    };

    pub fn apply(&self, p: Point) -> Point {
        Point::new(
            self.a * p.x - self.b * p.y + self.x,
            self.b * p.x + self.a * p.y + self.y,
        )
    }

    /// Turns and scales a direction, without the shift.
    pub fn turn(&self, d: Point) -> Point {
        Point::new(self.a * d.x - self.b * d.y, self.b * d.x + self.a * d.y)
    }

    /// First `self`, then `next`.
    pub fn then(&self, next: &Self) -> Self {
        let shift = next.apply(Point::new(self.x, self.y));
        Self {
            a: next.a * self.a - next.b * self.b,
            b: next.a * self.b + next.b * self.a,
            x: shift.x,
            y: shift.y,
        }
    }

    pub fn inverse(&self) -> Self {
        let n = self.a * self.a + self.b * self.b;
        let (a, b) = (self.a / n, -self.b / n);
        Self {
            a,
            b,
            x: -(a * self.x - b * self.y),
            y: -(b * self.x + a * self.y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_maps_corners_and_back() {
        let page = Rect::new(100.0, 50.0, 1600.0, 400.0).corners();
        let image = [
            Point::new(120.0, 40.0),
            Point::new(500.0, 60.0),
            Point::new(480.0, 170.0),
            Point::new(140.0, 160.0),
        ];
        let there = Homography::from_points(&page, &image).unwrap();
        let back = Homography::from_points(&image, &page).unwrap();
        for i in 0..4 {
            assert!(there.apply(page[i]).unwrap().distance(image[i]) < 1e-6);
        }
        let p = Point::new(777.0, 222.0);
        let q = back.apply(there.apply(p).unwrap()).unwrap();
        assert!(p.distance(q) < 1e-6);
    }

    #[test]
    fn similarity_inverse_and_order() {
        let s = Similarity {
            a: 0.9,
            b: 0.2,
            x: 13.0,
            y: -7.0,
        };
        let t = Similarity {
            a: 1.1,
            b: -0.1,
            x: 2.0,
            y: 5.0,
        };
        let p = Point::new(3.0, 4.0);
        assert!(s.inverse().apply(s.apply(p)).distance(p) < 1e-9);
        assert!(s.then(&t).apply(p).distance(t.apply(s.apply(p))) < 1e-9);
    }
}
