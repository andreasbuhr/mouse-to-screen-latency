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
    /// Brightness at full, half and quarter resolution.
    pub luma: [Plane; 3],
    /// Green minus the mean of red and blue, at half resolution. Green markers
    /// are strongly positive, magenta ones strongly negative, and white, grey
    /// and overexposed areas are close to zero.
    pub chroma: Plane,
}

impl Frame {
    /// Reuses the buffers of `self`. The size is cut to a multiple of four, so
    /// that the three resolutions line up exactly.
    pub fn load(&mut self, rgba: &[u8], width: usize, height: usize) {
        assert!(rgba.len() >= width * height * 4, "frame buffer too small");
        let (w, h) = (width & !3, height & !3);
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
        let [full, half, quarter] = &mut self.luma;
        full.halve(half);
        half.halve(quarter);
    }

    pub fn width(&self) -> usize {
        self.luma[0].w
    }

    pub fn height(&self) -> usize {
        self.luma[0].h
    }
}
