//! Writes an artificial webcam film as y4m, to be used as a fake camera in
//! Chrome. The camera is held in a hand.
//!
//! `cargo run --release --bin video OUT.y4m SECONDS DELAY_MS [PAGE.ppm
//! LAYOUT]`, where LAYOUT is ten numbers separated by commas: left, right, top
//! and bottom marker centre, marker size, x, y, width and height of the black
//! box, and cursor diameter. One pixel of the picture is one CSS pixel.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};

use sim::{Config, Texture, Webcam};
use tracker::Layout;
use tracker::geometry::{Point, Rect};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, seconds, delay, rest @ ..] = args.as_slice() else {
        return Err("arguments: OUT.y4m SECONDS DELAY_MS [PAGE.ppm LAYOUT]".into());
    };
    let config = Config {
        width: 1280,
        height: 720,
        delay: delay.parse::<f64>()? / 1000.0,
        ..sim::handheld()
    };
    let webcam = match rest {
        [page, layout] => {
            let page = Texture::from_ppm(&std::fs::read(page)?).ok_or("not a binary PPM file")?;
            let v: Vec<f64> = layout
                .split(',')
                .map(str::parse)
                .collect::<Result<_, _>>()?;
            let &[l, r, t, b, size, x, y, w, h, diameter] = v.as_slice() else {
                return Err("the layout needs ten numbers".into());
            };
            let layout = Layout {
                markers: [
                    Point::new(l, t),
                    Point::new(r, t),
                    Point::new(r, b),
                    Point::new(l, b),
                ],
                marker_size: size,
                area: Rect::new(x, y, w, h),
                cursor_diameter: diameter,
                screen: Rect::new(0.0, 0.0, page.w as f64, page.h as f64),
            };
            Webcam::with_page(config, layout, page)
        }
        _ => Webcam::new(config),
    };
    let (w, h) = (webcam.config.width, webcam.config.height);
    let fps = webcam.config.fps;
    let mut file = BufWriter::new(File::create(out)?);
    writeln!(file, "YUV4MPEG2 W{w} H{h} F{fps}:1 Ip A1:1 C420mpeg2")?;
    for i in 0..(seconds.parse::<f64>()? * fps) as usize {
        writeln!(file, "FRAME")?;
        write_yuv(&mut file, &webcam.frame(i), w, h)?;
    }
    Ok(())
}

/// Converts to 4:2:0, like the pictures of most webcams.
fn write_yuv(file: &mut impl Write, rgba: &[u8], w: usize, h: usize) -> std::io::Result<()> {
    let rgb = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]].map(f64::from)
    };
    let byte = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    let mut luma = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = rgb(x, y);
            luma.push(byte(16.0 + (65.481 * r + 128.553 * g + 24.966 * b) / 255.0));
        }
    }
    file.write_all(&luma)?;
    for [cr, cg, cb] in [[-37.797, -74.203, 112.0], [112.0, -93.786, -18.214]] {
        let mut plane = Vec::with_capacity(w * h / 4);
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let mut sum = 0.0;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let [r, g, b] = rgb(x + dx, y + dy);
                    sum += (cr * r + cg * g + cb * b) / 255.0;
                }
                plane.push(byte(128.0 + sum / 4.0));
            }
        }
        file.write_all(&plane)?;
    }
    Ok(())
}
