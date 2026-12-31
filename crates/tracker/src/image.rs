//! Brightness and colour planes of one camera frame.

/// A single-channel image. Values are 0 to 255 in the brightness planes.
#[derive(Clone, Default)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Plane {
    fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.px.resize(w * h, 0.0);
    }

    pub fn row(&self, y: usize) -> &[f32] {
        &self.px[y * self.w..(y + 1) * self.w]
    }

    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.px[y * self.w + x]
    }

    /// Value between the pixels. `None` outside of the image.
    pub fn sample(&self, x: f32, y: f32) -> Option<f32> {
        // Comparisons with NaN are false, which is what is needed here.
        if !(x >= 0.0 && y >= 0.0) {
            return None;
        }
        let (x0, y0) = (x as usize, y as usize);
        if x0 + 1 >= self.w || y0 + 1 >= self.h {
            return None;
        }
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let i = y0 * self.w + x0;
        let top = self.px[i] + (self.px[i + 1] - self.px[i]) * fx;
        let below = &self.px[i + self.w..i + self.w + 2];
        let bottom = below[0] + (below[1] - below[0]) * fx;
        Some(top + (bottom - top) * fy)
    }

    /// Averages 2x2 blocks.
    fn halve(&self, out: &mut Plane) {
        let (w, h) = (self.w / 2, self.h / 2);
        out.resize(w, h);
        for y in 0..h {
            let a = &self.row(2 * y)[..2 * w];
            let b = &self.row(2 * y + 1)[..2 * w];
            let target = &mut out.px[y * w..(y + 1) * w];
            for ((t, a), b) in target
                .iter_mut()
                .zip(a.as_chunks::<2>().0)
                .zip(b.as_chunks::<2>().0)
            {
                *t = (a[0] + a[1] + b[0] + b[1]) * 0.25;
            }
        }
    }
}

/// One camera frame, prepared for tracking.
#[derive(Clone, Default)]
pub struct Frame {
    /// Brightness at full, half, quarter and eighth resolution.
    pub luma: [Plane; 4],
    /// Green minus the mean of red and blue, at half resolution. Green markers
    /// are strongly positive, magenta ones strongly negative, and white, grey
    /// and overexposed areas are close to zero.
    pub chroma: Plane,
}

impl Frame {
    /// Reuses the buffers of `self`. The size is cut to a multiple of
    /// eight, so that the four resolutions line up exactly.
    pub fn load(&mut self, rgba: &[u8], width: usize, height: usize) {
        assert!(rgba.len() >= width * height * 4, "frame buffer too small");
        let (w, h) = (width & !7, height & !7);
        self.luma[0].resize(w, h);
        self.chroma.resize(w / 2, h / 2);
        self.chroma.px.fill(0.0);
        for y in 0..h {
            let source = rgba[y * width * 4..][..w * 4].as_chunks::<4>().0;
            let luma = &mut self.luma[0].px[y * w..(y + 1) * w];
            for (l, &[r, g, b, _]) in luma.iter_mut().zip(source) {
                *l = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
            }
            let chroma = &mut self.chroma.px[y / 2 * (w / 2)..][..w / 2];
            for (c, [p, q]) in chroma.iter_mut().zip(source.as_chunks::<2>().0) {
                let green = i32::from(p[1]) + i32::from(q[1]);
                let other = i32::from(p[0]) + i32::from(q[0]) + i32::from(p[2]) + i32::from(q[2]);
                *c += (2 * green - other) as f32 * 0.125;
            }
        }
        for level in 1..self.luma.len() {
            let (larger, smaller) = self.luma.split_at_mut(level);
            larger[level - 1].halve(&mut smaller[0]);
        }
    }

    pub fn width(&self) -> usize {
        self.luma[0].w
    }

    pub fn height(&self) -> usize {
        self.luma[0].h
    }
}
