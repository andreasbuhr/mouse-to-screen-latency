//! The tracker against the artificial webcam. The delay is known, so the tests
//! can demand that the result is right and not only plausible.

use sim::{Config, Webcam, quad, scenes};
use tracker::{Status, Tracker};

fn run(tracker: &mut Tracker, webcam: &Webcam, from: f64, to: f64) {
    let (w, h) = (webcam.config.width, webcam.config.height);
    let fps = webcam.config.fps;
    for i in (from * fps) as usize..(to * fps) as usize {
        tracker.process(&webcam.frame(i), w, h, webcam.time(i));
    }
}

fn scene(name: &str) -> Webcam {
    let found = scenes().into_iter().find(|(n, _)| *n == name);
    Webcam::new(found.unwrap_or_else(|| panic!("no scene {name}")).1)
}

fn check_delay(name: &str, tolerance: f64) {
    let webcam = scene(name);
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &webcam, 0.0, 11.5);
    assert_eq!(tracker.status(), Status::Measured, "{name}");
    let measured = tracker.last().expect("it says so").fit.delay;
    let error = measured - webcam.config.delay;
    assert!(
        error.abs() < tolerance,
        "{name}: off by {:.1} ms",
        error * 1e3
    );
}

#[test]
fn standard() {
    check_delay("standard, 80 ms", 0.002);
}

#[test]
fn slow_camera_in_a_dark_room() {
    check_delay("15 fps, dark room", 0.003);
}

#[test]
fn dazzled_camera() {
    check_delay("overexposed screen", 0.002);
}

#[test]
fn camera_at_the_side() {
    check_delay("camera at the side", 0.002);
}

#[test]
fn camera_on_its_side() {
    check_delay("camera turned", 0.002);
}

#[test]
fn other_movement_in_the_picture() {
    check_delay("somebody walks by", 0.002);
}

#[test]
fn unrelated_movement_gives_no_result() {
    let webcam = scene("unrelated movement");
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &webcam, 0.0, 14.0);
    assert!(tracker.last().is_none());
}

#[test]
fn tells_that_the_mouse_is_missing() {
    let webcam = scene("mouse stands still");
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &webcam, 0.0, 6.0);
    assert_eq!(tracker.status(), Status::NoMouse);
}

#[test]
fn keeps_the_result_during_a_pause() {
    let webcam = Webcam::new(Config {
        stop_at: 9.0,
        ..Config::default()
    });
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &webcam, 0.0, 14.0);
    assert_eq!(tracker.status(), Status::NoMovement);
    let measured = tracker.last().expect("there was time to measure").fit.delay;
    assert!((measured - 0.08).abs() < 0.002);
}

#[test]
fn recovers_when_the_camera_was_moved() {
    let before = Webcam::new(Config::default());
    let after = Webcam::new(Config {
        screen: quad([150.0, 40.0, 500.0, 30.0, 495.0, 225.0, 155.0, 222.0]),
        desk: quad([180.0, 240.0, 500.0, 240.0, 590.0, 356.0, 90.0, 356.0]),
        delay: 0.04,
        ..Config::default()
    });
    let mut tracker = Tracker::new(before.layout);
    run(&mut tracker, &before, 0.0, 8.0);
    assert_eq!(tracker.status(), Status::Measured);
    run(&mut tracker, &after, 8.0, 20.0);
    assert_eq!(tracker.status(), Status::Measured);
    let measured = tracker.last().expect("it says so").fit.delay;
    assert!((measured - 0.04).abs() < 0.002, "{measured}");
}
