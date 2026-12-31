//! Measures the delay between a mouse and the cursor on the screen from the
//! pictures of a camera that sees both.
//!
//! This crate knows nothing about browsers. It takes frames with time stamps
//! and can be tested with artificial ones, see the `sim` crate.

pub mod cursor;
pub mod geometry;
pub mod image;
pub mod lag;
pub mod markers;
pub mod mouse;

use std::collections::VecDeque;

use cursor::CursorTracker;
use geometry::{Homography, Point, Rect};
use image::{Frame, Plane};
use lag::{Match, Sample};
use mouse::{MouseTracker, orient, spread};

/// Seconds that one measurement looks back.
pub const WINDOW: f64 = 10.0;
/// Seconds of tracking needed for a first result.
const MIN_WINDOW: f64 = 6.0;
/// Seconds between two evaluations.
const INTERVAL: f64 = 1.0;

/// Where things are on the page, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Centres of the markers: top left, top right, bottom right, bottom left.
    pub markers: [Point; 4],
    /// Side length of the square markers.
    pub marker_size: f64,
    /// The black box.
    pub area: Rect,
    pub cursor_diameter: f64,
    /// The whole screen, relative to the page. The mouse cannot be in there.
    pub screen: Rect,
}

#[derive(Clone, Debug)]
pub struct Measurement {
    pub fit: Match,
    /// Seconds that it looks back.
    pub window: f64,
    /// Time of the last frame that went into it.
    pub t: f64,
}

/// What the user has to do next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    /// The markers are not visible.
    NoBox,
    /// No cursor in the black box.
    NoCursor,
    /// The cursor is visible but stands still.
    NoMovement,
    /// The cursor moves, but nothing outside the screen does.
    NoMouse,
    /// Everything is visible, `0.0..1.0` of the needed time has passed.
    Collecting(f64),
    /// The two movements do not belong together, or the result is not certain.
    Unclear,
    Measured,
}

pub struct Tracker {
    layout: Layout,
    frame: Frame,
    previous: Frame,
    before_previous: Plane,
    frames: u64,
    t: f64,
    previous_t: f64,
    corners: Option<Corners>,
    cursor_tracker: CursorTracker,
    cursor_at: Option<Point>,
    cursor: VecDeque<Sample>,
    pub mouse: MouseTracker,
    evaluated: f64,
    status: Status,
    fit: Option<Match>,
    /// Seconds that `fit` covers.
    window: f64,
    last: Option<Measurement>,
}

struct Corners {
    image: [Point; 4],
    to_image: Homography,
    to_page: Homography,
    seen: f64,
    /// The black box in the image.
    area: [Point; 4],
    /// The whole screen in the image.
    screen: [Point; 4],
    cursor_diameter: f64,
}

impl Corners {
    fn new(image: [Point; 4], layout: &Layout, seen: f64) -> Option<Self> {
        let to_image = Homography::from_points(&layout.markers, &image)?;
        let to_page = Homography::from_points(&image, &layout.markers)?;
        // A small distance to the edge keeps its blur out of the picture.
        let area = to_image.apply_all(layout.area.grow(-4.0).corners())?;
        // Add the frame around the screen. If the whole screen cannot be
        // mapped, for example on a wall of screens, take what is known.
        let screen = to_image
            .apply_all(layout.screen.grow(0.015 * layout.screen.w).corners())
            .or_else(|| to_image.apply_all(layout.area.grow(100.0).corners()))?;
        let middle = Point::new(
            layout.area.x + layout.area.w / 2.0,
            layout.area.y + layout.area.h / 2.0,
        );
        Some(Self {
            image,
            to_image,
            to_page,
            seen,
            area,
            screen,
            cursor_diameter: layout.cursor_diameter * to_image.area_scale(middle)?.sqrt(),
        })
    }
}

impl Tracker {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            frame: Frame::default(),
            previous: Frame::default(),
            before_previous: Plane::default(),
            frames: 0,
            t: f64::MIN,
            previous_t: f64::MIN,
            corners: None,
            cursor_tracker: CursorTracker::default(),
            cursor_at: None,
            cursor: VecDeque::new(),
            mouse: MouseTracker::default(),
            evaluated: f64::MIN,
            status: Status::NoBox,
            fit: None,
            window: 0.0,
            last: None,
        }
    }

    /// Call this when the page was resized or scrolled.
    pub fn set_layout(&mut self, layout: Layout) {
        if layout != self.layout {
            self.layout = layout;
            self.corners = None;
            self.forget();
        }
    }

    /// Most cameras read their picture row by row. If the mouse is filmed
    /// further down than the cursor, it is also filmed later, and the measured
    /// delay is too long by that time. The camera does not tell how fast it
    /// reads, but reading a picture cannot take longer than the time between
    /// two pictures. This is the upper limit of the error in seconds, negative
    /// if the delay is measured too short.
    pub fn shutter_error_limit(&self) -> Option<f64> {
        let area = self.corners.as_ref()?.area;
        let cursor = area.iter().map(|p| p.y).sum::<f64>() / 4.0;
        let track = &self.mouse.chosen()?.track;
        let mouse = track.iter().map(|p| p.at.y).sum::<f64>() / track.len() as f64;
        let interval = lag::frame_interval(&self.cursor)?;
        Some((mouse - cursor) / self.frame.height() as f64 * interval)
    }

    /// Starts over, for example after the camera was moved.
    fn forget(&mut self) {
        self.cursor_tracker.reset();
        self.cursor_at = None;
        self.cursor.clear();
        self.mouse.reset();
        self.fit = None;
    }

    /// Takes one camera frame. `t` is the time of recording in seconds.
    pub fn process(&mut self, rgba: &[u8], width: usize, height: usize, t: f64) {
        let resized = (width & !3, height & !3) != (self.frame.width(), self.frame.height());
        // A new camera, a hidden page or a suspended computer.
        if resized || t < self.t || t > self.t + 1.0 {
            self.forget();
            self.corners = None;
            self.frames = 0;
            self.evaluated = t;
        } else if t == self.t {
            return;
        }
        std::mem::swap(&mut self.before_previous, &mut self.previous.luma[2]);
        std::mem::swap(&mut self.previous, &mut self.frame);
        self.frame.load(rgba, width, height);
        self.previous_t = self.t;
        self.t = t;
        self.frames += 1;
        let dt = if self.frames > 1 {
            t - self.previous_t
        } else {
            1.0 / 30.0
        };

        // The camera stands still, so an occasional check is enough.
        let every = if self.corners.is_some() { 8 } else { 2 };
        if self.frames % every == 1 {
            self.update_corners();
        }
        self.follow_cursor(dt);
        self.follow_mouse(dt);
        if t - self.evaluated >= INTERVAL {
            self.evaluated = t;
            self.evaluate();
        }
    }

    fn update_corners(&mut self) {
        let Some(found) = markers::find(&self.frame, &self.layout) else {
            // A hand in front of a marker is no reason to start over.
            if self.corners.as_ref().is_some_and(|c| self.t - c.seen > 3.0) {
                self.corners = None;
                self.forget();
            }
            return;
        };
        let mut image = found;
        if let Some(old) = &self.corners {
            let moved = (0..4)
                .map(|i| old.image[i].distance(found[i]))
                .fold(0.0, f64::max);
            if moved > 4.0 {
                self.forget();
            } else {
                for (new, old) in image.iter_mut().zip(old.image) {
                    *new = old.lerp(*new, 0.2);
                }
            }
        }
        self.corners = Corners::new(image, &self.layout, self.t);
    }

    fn follow_cursor(&mut self, dt: f64) {
        self.cursor_at = None;
        let Some(corners) = &self.corners else { return };
        self.cursor_at = self.cursor_tracker.track(
            &self.frame.luma[0],
            &corners.area,
            corners.cursor_diameter,
            dt,
        );
        if let Some(p) = self.cursor_at.and_then(|p| corners.to_page.apply(p)) {
            self.cursor.push_back(Sample { t: self.t, x: p.x });
        }
        while self.cursor.front().is_some_and(|s| s.t < self.t - WINDOW) {
            self.cursor.pop_front();
        }
    }

    fn follow_mouse(&mut self, dt: f64) {
        let Some(corners) = &self.corners else { return };
        if self.frames.is_multiple_of(3) {
            self.mouse.discover(
                &self.before_previous,
                &self.previous,
                &self.frame.luma[2],
                self.previous_t,
                &corners.screen,
            );
        }
        self.mouse.follow(&self.frame, self.t, dt, WINDOW);
    }

    fn evaluate(&mut self) {
        self.fit = None;
        self.status = self.next_status();
        if let (Status::Measured, Some(fit)) = (self.status, &self.fit) {
            self.last = Some(Measurement {
                fit: fit.clone(),
                window: self.window,
                t: self.t,
            });
        }
    }

    fn next_status(&mut self) -> Status {
        let Some(right) = self.right() else {
            return Status::NoBox;
        };
        let now = self.t;
        let cursor = self.cursor.make_contiguous();
        self.mouse.judge(cursor, now, WINDOW, right);

        let recent = now - 2.0;
        if cursor.last().is_none_or(|s| s.t < now - 0.7) {
            return Status::NoCursor;
        }
        if spread(cursor, recent) < 0.3 * self.layout.cursor_diameter {
            return Status::NoMovement;
        }
        let Some(patch) = self.mouse.chosen() else {
            return Status::NoMouse;
        };
        let start = (now - WINDOW).max(patch.born()).max(cursor[0].t);
        if now - start < MIN_WINDOW {
            return Status::Collecting((now - start) / MIN_WINDOW);
        }
        let (axis, _) = patch.movement(start);
        let (axis, either_sign) = orient(axis, right);
        let track = patch.along(axis, start);
        self.fit = lag::compare(&track, cursor, start, now, either_sign);
        self.window = now - start;
        match &self.fit {
            Some(m)
                if m.correlation > 0.9 && m.error < 0.015 && (-0.03..0.45).contains(&m.delay) =>
            {
                Status::Measured
            }
            _ => Status::Unclear,
        }
    }

    /// The direction in the image that is to the right on the screen.
    fn right(&self) -> Option<Point> {
        let corners = self.corners.as_ref()?;
        let [a, b, c, d] = corners.image;
        let (x, y) = (b.x - a.x + c.x - d.x, b.y - a.y + c.y - d.y);
        let length = x.hypot(y);
        Some(Point::new(x / length, y / length))
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Time of the newest frame.
    pub fn now(&self) -> f64 {
        self.t
    }

    /// The latest comparison, whether it was good enough or not.
    pub fn fit(&self) -> Option<&Match> {
        self.fit.as_ref()
    }

    /// The latest successful measurement.
    pub fn last(&self) -> Option<&Measurement> {
        self.last.as_ref()
    }

    /// Size of the image that all positions refer to.
    pub fn size(&self) -> (usize, usize) {
        (self.frame.width(), self.frame.height())
    }

    /// Brightness of the newest frame.
    pub fn picture(&self) -> &Plane {
        &self.frame.luma[0]
    }

    /// Marker positions in the image.
    pub fn marker_positions(&self) -> Option<[Point; 4]> {
        self.corners.as_ref().map(|c| c.image)
    }

    /// Outline of the black box in the image.
    pub fn area_outline(&self) -> Option<[Point; 4]> {
        self.corners.as_ref().map(|c| c.area)
    }

    /// Outline of the screen in the image.
    pub fn screen_outline(&self) -> Option<[Point; 4]> {
        self.corners.as_ref().map(|c| c.screen)
    }

    /// The cursor in the image, with its size there.
    pub fn cursor_position(&self) -> Option<(Point, f64)> {
        Some((self.cursor_at?, self.corners.as_ref()?.cursor_diameter))
    }

    /// Maps a point of the page to the image.
    pub fn to_image(&self, p: Point) -> Option<Point> {
        self.corners.as_ref()?.to_image.apply(p)
    }

    /// Left/right position of the cursor on the page over time.
    pub fn cursor_track(&self) -> impl Iterator<Item = Sample> + '_ {
        self.cursor.iter().copied()
    }

    /// Left/right position of the mouse in the image over time.
    pub fn mouse_track(&self) -> Vec<Sample> {
        let (Some(patch), Some(right)) = (self.mouse.chosen(), self.right()) else {
            return Vec::new();
        };
        let (axis, _) = patch.movement(self.t - WINDOW);
        patch.along(orient(axis, right).0, self.t - WINDOW)
    }
}
