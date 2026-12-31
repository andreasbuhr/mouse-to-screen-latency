//! Prints how far the measured delay is from the true one, for many scenes.
//!
//! `cargo run --release --bin accuracy [name]`

use sim::{Webcam, scenes};
use tracker::{Status, Tracker};

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    println!(
        "{:<24} {:>8} {:>8} {:>7} {:>6} {:>6}  results in 15 s, ms per frame",
        "scene", "true", "measured", "error", "+-", "match"
    );
    for (name, config) in scenes().into_iter().filter(|(n, _)| n.contains(&filter)) {
        let webcam = Webcam::new(config);
        let mut tracker = Tracker::new(webcam.layout);
        let (w, h) = (webcam.config.width, webcam.config.height);
        let mut results = Vec::new();
        let mut states = String::new();
        let mut spent = std::time::Duration::ZERO;
        let frames = (15.0 * webcam.config.fps) as usize;
        for i in 0..frames {
            let rgba = webcam.frame(i);
            let start = std::time::Instant::now();
            tracker.process(&rgba, w, h, webcam.time(i));
            spent += start.elapsed();
            if (i + 1) % webcam.config.fps as usize == 0 {
                states.push(match tracker.status() {
                    Status::NoBox => 'b',
                    Status::NoCursor => 'c',
                    Status::NoMovement => 's',
                    Status::NoMouse => 'm',
                    Status::Collecting(_) => '.',
                    Status::Unclear => '?',
                    Status::Measured => '#',
                });
                if tracker.status() == Status::Measured {
                    results.extend(tracker.fit().map(|f| f.delay));
                }
            }
        }
        let c = &webcam.config;
        let (mouse_row, cursor_row) = webcam.rows();
        let expected = c.delay + (mouse_row - cursor_row) * c.readout;
        let per_frame = spent.as_secs_f64() * 1000.0 / frames as f64;
        match tracker.last() {
            Some(m) => println!(
                "{name:<24} {:>8.1} {:>8.1} {:>+7.1} {:>6.1} {:>6.3}  {states} {per_frame:.2}{}",
                c.delay * 1e3,
                m.fit.delay * 1e3,
                (m.fit.delay - c.delay) * 1e3,
                m.fit.error * 1e3,
                m.fit.correlation,
                if c.readout > 0.0 {
                    format!("  (shutter explains {:+.1})", (expected - c.delay) * 1e3)
                } else {
                    String::new()
                }
            ),
            None => println!(
                "{name:<24} {:>8.1} {:>8}  {:>29} {states} {per_frame:.2}",
                c.delay * 1e3,
                "-",
                ""
            ),
        }
    }
}
