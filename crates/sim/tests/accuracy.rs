//! The tracker against the artificial webcam. The delay is known, so the tests
//! can demand that the result is right and not only plausible.

use sim::{Camera, Config, Webcam, handheld, scenes};
use tracker::{Status, Tracker};

fn run(tracker: &mut Tracker, webcam: &mut Webcam, from: f64, to: f64) {
    let (w, h) = (webcam.config.width, webcam.config.height);
    let fps = webcam.config.fps;
    for i in (from * fps) as usize..(to * fps) as usize {
        webcam.marker_light = tracker.marker_light();
        tracker.process(&webcam.frame(i), w, h, webcam.time(i));
        if let Some(found) = tracker.marker_positions() {
            let truth = webcam.markers(i);
            let off = (0..4)
                .map(|k| truth[k].distance(found[k]))
                .fold(0.0, f64::max);
            assert!(
                off < 0.02 * w as f64,
                "wrong place for the box: {found:?}, not {truth:?}"
            );
        }
    }
}

fn scene(name: &str) -> Webcam {
    let found = scenes().into_iter().find(|(n, _)| *n == name);
    Webcam::new(found.unwrap_or_else(|| panic!("no scene {name}")).1)
}

fn check_delay(name: &str, tolerance: f64) {
    let mut webcam = scene(name);
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &mut webcam, 0.0, 11.5);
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
    check_delay("another screen", 0.002);
}

#[test]
fn camera_in_the_hand() {
    check_delay("in the hand", 0.0025);
}

#[test]
fn camera_in_a_shaky_hand() {
    check_delay("in a shaky hand", 0.003);
}

#[test]
fn camera_in_the_hand_over_a_plain_desk() {
    check_delay("in the hand, plain desk", 0.003);
}

#[test]
fn overexposed_laptop() {
    check_delay("laptop in a dim room", 0.003);
}

/// The white frame around the mouse may grow, but it must not slip on the desk.
#[test]
fn reference_frame_sticks_to_the_desk() {
    let mut webcam = Webcam::new(Config {
        seed: 31,
        ..handheld()
    });
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &mut webcam, 0.0, 8.0);
    let (w, h) = (webcam.config.width, webcam.config.height);
    let point = tracker
        .mouse
        .range()
        .expect("the mouse is tracked")
        .center();
    // Where on the real desk is this point, according to the tracker?
    let place = |tracker: &Tracker, webcam: &Webcam, frame: usize| {
        webcam.desk_position(tracker.desk_to_image().apply(point), frame)
    };
    let start = place(&tracker, &webcam, 239);
    for i in 240..360 {
        tracker.process(&webcam.frame(i), w, h, webcam.time(i));
        let off = start.distance(place(&tracker, &webcam, i));
        assert!(off < 0.5, "slipped by {off:.1} cm");
    }
}

#[test]
fn unrelated_movement_gives_no_result() {
    let mut webcam = scene("unrelated movement");
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &mut webcam, 0.0, 14.0);
    assert!(tracker.last().is_none());
}

#[test]
fn tells_that_the_mouse_is_missing() {
    let mut webcam = scene("mouse stands still");
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &mut webcam, 0.0, 6.0);
    assert_eq!(tracker.status(), Status::NoMouse);
}

#[test]
fn keeps_the_result_during_a_pause() {
    let mut webcam = Webcam::new(Config {
        stop_at: 9.0,
        ..Config::default()
    });
    let mut tracker = Tracker::new(webcam.layout);
    run(&mut tracker, &mut webcam, 0.0, 14.0);
    assert_eq!(tracker.status(), Status::NoMovement);
    let measured = tracker.last().expect("there was time to measure").fit.delay;
    assert!((measured - 0.08).abs() < 0.002);
}

#[test]
fn recovers_when_the_camera_was_moved() {
    let mut before = Webcam::new(Config::default());
    let mut after = Webcam::new(Config {
        camera: Camera {
            at: [30.0, -70.0, 70.0],
            ..Camera::default()
        },
        delay: 0.04,
        ..Config::default()
    });
    let mut tracker = Tracker::new(before.layout);
    run(&mut tracker, &mut before, 0.0, 8.0);
    assert_eq!(tracker.status(), Status::Measured);
    run(&mut tracker, &mut after, 8.0, 20.0);
    assert_eq!(tracker.status(), Status::Measured);
    let measured = tracker.last().expect("it says so").fit.delay;
    assert!((measured - 0.04).abs() < 0.002, "{measured}");
}
