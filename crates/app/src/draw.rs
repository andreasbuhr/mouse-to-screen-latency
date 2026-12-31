//! Draws the camera picture with the tracking on top, and the graphs.

use tracker::geometry::Point;
use tracker::lag::{self, Sample};
use tracker::mouse::PATCH;
use tracker::{Tracker, WINDOW};
use wasm_bindgen::{Clamped, prelude::*};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData, Window};

// None of these colours leans towards green or magenta, the colours of the
// markers. The screen is in the picture that is searched for them.
const MOUSE: &str = "#ff9a3c";
const CURSOR: &str = "#58a8f8";
const TEXT: &str = "#cdd1d8";
const QUIET: &str = "#8b919c";
const LINE: &str = "#33373f";

pub fn context(canvas: &HtmlCanvasElement) -> CanvasRenderingContext2d {
    canvas
        .get_context("2d")
        .ok()
        .flatten()
        .expect("every browser has a 2d context")
        .unchecked_into()
}

/// Shows the very picture that was tracked. The video itself would already be
/// one picture ahead, and the marks would seem to trail behind.
pub fn view(
    canvas: &HtmlCanvasElement,
    g: &CanvasRenderingContext2d,
    tracker: &Tracker,
    buffer: &mut Vec<u8>,
) -> Result<(), JsValue> {
    let (w, h) = tracker.size();
    if canvas.width() as usize != w || canvas.height() as usize != h {
        canvas.set_width(w as u32);
        canvas.set_height(h as u32);
    }
    // Shades of grey, so that the coloured marks stand out and the filmed
    // page shows no second set of coloured markers.
    buffer.clear();
    for &luma in &tracker.picture().px {
        let v = (0.8 * luma) as u8;
        buffer.extend_from_slice(&[v, v, v, 255]);
    }
    let image = ImageData::new_with_u8_clamped_array(Clamped(buffer), w as u32)?;
    g.put_image_data(&image, 0.0, 0.0)?;

    // White is what stands still: the box for the cursor, and a part of the
    // desk for the mouse. Both frames move only as the camera moves.
    let unit = w as f64 / 640.0;
    g.set_line_width(2.0 * unit);
    g.set_stroke_style_str("#ffffff");
    for outline in [tracker.area_outline(), tracker.mouse_range()]
        .iter()
        .flatten()
    {
        polygon(g, outline);
        g.stroke();
    }
    for p in tracker.marker_positions().iter().flatten() {
        g.set_line_width(2.0 * unit);
        g.begin_path();
        let r = 7.0 * unit;
        g.rect(p.x - r, p.y - r, 2.0 * r, 2.0 * r);
        g.stroke();
    }

    // Other places that move, from which the tracker chose one.
    let now = tracker.now();
    let to_image = tracker.desk_to_image();
    let chosen = tracker.mouse.chosen();
    g.set_fill_style_str(MOUSE);
    for patch in &tracker.mouse.patches {
        if chosen.is_some_and(|c| c.id == patch.id) || !patch.visible(now) {
            continue;
        }
        let p = to_image.apply(patch.center());
        let r = 1.5 * unit;
        g.fill_rect(p.x - r, p.y - r, 2.0 * r, 2.0 * r);
    }
    if let Some(patch) = chosen {
        g.set_stroke_style_str(MOUSE);
        g.set_line_width(1.5 * unit);
        g.begin_path();
        for position in patch.track.iter().rev().take_while(|p| p.t > now - 0.6) {
            let p = to_image.apply(position.at);
            g.line_to(p.x, p.y);
        }
        g.stroke();
        if patch.visible(now) {
            let (p, side) = (to_image.apply(patch.center()), PATCH as f64);
            g.set_line_width(3.0 * unit);
            g.stroke_rect(p.x - side / 2.0, p.y - side / 2.0, side, side);
        }
    }
    if let Some((p, diameter)) = tracker.cursor_position() {
        g.set_stroke_style_str(CURSOR);
        g.set_line_width(3.0 * unit);
        g.begin_path();
        g.arc(
            p.x,
            p.y,
            diameter / 2.0 + 5.0 * unit,
            0.0,
            std::f64::consts::TAU,
        )?;
        g.stroke();
    }
    Ok(())
}

fn polygon(g: &CanvasRenderingContext2d, corners: &[Point]) {
    g.begin_path();
    for p in corners {
        g.line_to(p.x, p.y);
    }
    g.close_path();
}

/// A canvas whose coordinates are CSS pixels, sharp on every display.
pub struct Chart {
    canvas: HtmlCanvasElement,
    g: CanvasRenderingContext2d,
    w: f64,
    h: f64,
    /// Font size of the page.
    em: f64,
}

impl Chart {
    pub fn new(canvas: HtmlCanvasElement) -> Self {
        let g = context(&canvas);
        Self {
            canvas,
            g,
            w: 0.0,
            h: 0.0,
            em: 14.0,
        }
    }

    fn start(&mut self, window: &Window) -> Result<(), JsValue> {
        let ratio = window.device_pixel_ratio();
        (self.w, self.h) = (
            f64::from(self.canvas.client_width()),
            f64::from(self.canvas.client_height()),
        );
        let (w, h) = ((self.w * ratio) as u32, (self.h * ratio) as u32);
        if (self.canvas.width(), self.canvas.height()) != (w, h) {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
            self.em = window
                .get_computed_style(&self.canvas)?
                .and_then(|s| s.get_property_value("font-size").ok())
                .and_then(|v| v.trim_end_matches("px").parse().ok())
                .unwrap_or(14.0);
        }
        self.g.set_transform(ratio, 0.0, 0.0, ratio, 0.0, 0.0)?;
        self.g.clear_rect(0.0, 0.0, self.w, self.h);
        self.g
            .set_font(&format!("{}px system-ui, sans-serif", 0.9 * self.em));
        self.g.set_line_join("round");
        self.g.set_line_width(1.0);
        Ok(())
    }

    fn text(&self, text: &str, x: f64, y: f64, align: &str, color: &str) -> Result<(), JsValue> {
        self.g.set_text_align(align);
        self.g.set_fill_style_str(color);
        self.g.fill_text(text, x, y)
    }

    fn line(&self, x0: f64, y0: f64, x1: f64, y1: f64, color: &str) {
        self.g.set_stroke_style_str(color);
        self.g.begin_path();
        self.g.move_to(x0, y0);
        self.g.line_to(x1, y1);
        self.g.stroke();
    }

    /// Mouse and cursor position over the last seconds.
    pub fn tracks(&mut self, window: &Window, tracker: Option<&Tracker>) -> Result<(), JsValue> {
        self.start(window)?;
        let em = self.em;
        let (left, right) = (0.6 * em, self.w - 0.6 * em);
        let bottom = self.h - 1.5 * em;
        let x = |ago: f64| right - ago / WINDOW * (right - left);
        for ago in 0..=WINDOW as i32 {
            let x = x(f64::from(ago)).round() - 0.5;
            self.line(x, 0.3 * em, x, bottom, LINE);
        }
        self.text("now", right, self.h - 0.35 * em, "right", QUIET)?;
        self.text("5 s ago", x(5.0), self.h - 0.35 * em, "center", QUIET)?;
        self.text("10 s ago", left, self.h - 0.35 * em, "left", QUIET)?;

        let now = tracker.map_or(0.0, Tracker::now);
        let mouse = tracker.map(Tracker::mouse_track).unwrap_or_default();
        let cursor: Vec<Sample> = tracker
            .into_iter()
            .flat_map(Tracker::cursor_track)
            .collect();
        let lane = bottom / 2.0;
        let lanes = [
            ("Mouse, left and right", MOUSE, mouse),
            ("Cursor, left and right", CURSOR, cursor),
        ];
        for (i, (name, color, samples)) in lanes.iter().enumerate() {
            let top = i as f64 * lane;
            let (low, high) = (top + lane - 0.35 * em, top + 1.6 * em);
            self.curve(samples, |t| x(now - t), low, high, color);
            // On a dark ground, so that the curve does not disturb the text.
            let width = self.g.measure_text(name)?.width();
            self.g.set_fill_style_str("#1b1e23");
            self.g
                .fill_rect(left, top + 0.2 * em, width + 0.8 * em, 1.25 * em);
            self.text(name, left + 0.2 * em, top + 1.15 * em, "left", color)?;
        }
        Ok(())
    }

    fn curve(&self, samples: &[Sample], x: impl Fn(f64) -> f64, low: f64, high: f64, color: &str) {
        let min = samples.iter().fold(f64::MAX, |m, s| m.min(s.x));
        let max = samples.iter().fold(f64::MIN, |m, s| m.max(s.x));
        if samples.len() < 2 {
            return;
        }
        // Do not blow up the noise of a mouse at rest.
        let span = (max - min).max(8.0);
        let middle = (max + min) / 2.0;
        self.g.set_stroke_style_str(color);
        self.g.set_line_width(2.0);
        self.g.begin_path();
        let mut last = f64::MIN;
        for s in samples {
            let y = low + (high - low) * (0.5 + (s.x - middle) / span);
            if s.t - last > 0.25 {
                self.g.move_to(x(s.t), y);
            } else {
                self.g.line_to(x(s.t), y);
            }
            last = s.t;
        }
        self.g.stroke();
        self.g.set_line_width(1.0);
    }

    /// How well both movements match, for every shift in time.
    pub fn matches(&mut self, window: &Window, tracker: Option<&Tracker>) -> Result<(), JsValue> {
        self.start(window)?;
        let em = self.em;
        let (left, right) = (0.6 * em, self.w - 0.6 * em);
        let (top, bottom) = (1.7 * em, self.h - 1.5 * em);
        let (first, last) = (lag::shift_of(0), f64::from(lag::MAX_SHIFT) * 0.004);
        let x = |shift: f64| left + (shift - first) / (last - first) * (right - left);
        for step in -1..=5 {
            let shift = f64::from(step) * 0.1;
            let at = x(shift).round() - 0.5;
            self.line(at, top - 0.4 * em, at, bottom, LINE);
            let align = match step {
                -1 => "left",
                5 => "right",
                _ => "center",
            };
            let label = if step == 5 {
                "500 ms".to_owned()
            } else {
                format!("{}", step * 100)
            };
            self.text(&label, x(shift), self.h - 0.35 * em, align, QUIET)?;
        }
        self.text(
            "Match of both curves when the mouse curve is shifted by",
            left + 0.2 * em,
            1.05 * em,
            "left",
            QUIET,
        )?;
        let Some(fit) = tracker.and_then(Tracker::fit) else {
            return Ok(());
        };
        let y = |c: f64| bottom - c.clamp(-0.05, 1.0).max(0.0) * (bottom - top);
        self.g.set_stroke_style_str(TEXT);
        self.g.set_line_width(2.0);
        self.g.begin_path();
        for (i, &c) in fit.curve.iter().enumerate() {
            self.g.line_to(x(lag::shift_of(i)), y(c));
        }
        self.g.stroke();
        self.g.set_fill_style_str("#ffffff");
        self.g.begin_path();
        self.g.arc(
            x(fit.delay),
            y(fit.correlation),
            0.35 * em,
            0.0,
            std::f64::consts::TAU,
        )?;
        self.g.fill();
        Ok(())
    }
}
