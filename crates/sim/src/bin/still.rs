//! Writes one frame of a scene as PPM, to look at it.
//!
//! `cargo run --release --bin still "in the hand" 1.5 OUT.ppm`

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, time, out] = args.as_slice() else {
        return Err("arguments: SCENE SECONDS OUT.ppm".into());
    };
    let (_, config) = sim::scenes()
        .into_iter()
        .find(|(n, _)| n == name)
        .ok_or("no such scene")?;
    let webcam = sim::Webcam::new(config);
    let (w, h) = (webcam.config.width, webcam.config.height);
    let rgba = webcam.frame((time.parse::<f64>()? * webcam.config.fps) as usize);
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    for pixel in rgba.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    std::fs::write(out, ppm)?;
    Ok(())
}
