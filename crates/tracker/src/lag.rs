//! Determines the time shift at which two movements match best.

/// Spacing of the common time grid in seconds.
const STEP: f64 = 0.004;
/// Range of shifts to try, in grid steps: -100 ms to 500 ms. Negative delays
/// are impossible, but showing them makes a wrong result recognisable.
pub const MIN_SHIFT: i32 = -25;
pub const MAX_SHIFT: i32 = 125;
/// Number of parts the window is cut into to judge the scatter.
const PARTS: usize = 5;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Seconds.
    pub t: f64,
    pub x: f64,
}

#[derive(Clone, Debug)]
pub struct Match {
    /// Seconds by which the second movement lags behind the first.
    pub delay: f64,
    /// Statistical uncertainty of `delay` in seconds, one standard error.
    pub error: f64,
    /// Correlation at the best shift, 1 for a perfect match.
    pub correlation: f64,
    /// Correlation for every shift from `MIN_SHIFT` to `MAX_SHIFT`.
    pub curve: Vec<f64>,
}

/// Seconds that belong to an index of `Match::curve`.
pub fn shift_of(index: usize) -> f64 {
    (index as i32 + MIN_SHIFT) as f64 * STEP
}

/// Compares two movements between `start` and `end`.
///
/// Both are recorded by the same camera, so they share their time stamps and
/// the delay of the camera cancels out. The comparison uses speeds instead of
/// positions: pointer acceleration makes the cursor position drift away from
/// the mouse position, while the speeds stay in step.
///
/// With `either_sign`, movements in opposite directions count as a match too.
pub fn compare(
    first: &[Sample],
    second: &[Sample],
    start: f64,
    end: f64,
    either_sign: bool,
) -> Option<Match> {
    let width = smoothing(second);
    let n = ((end - start) / STEP) as usize;
    let a = speeds(first, start, n, width);
    let b = speeds(second, start, n, width);

    let shifts = || MIN_SHIFT..=MAX_SHIFT;
    let whole: Vec<Sums> = shifts().map(|s| Sums::of(&a, &b, s, 0, n)).collect();
    // Half of the window has to be usable at every shift.
    if whole.iter().any(|s| s.n * 2.0 < n as f64) {
        return None;
    }
    let mut curve: Vec<f64> = whole.iter().map(Sums::correlation).collect();
    if either_sign {
        let strongest = curve
            .iter()
            .fold(0.0_f64, |m, &c| if c.abs() > m.abs() { c } else { m });
        if strongest < 0.0 {
            curve.iter_mut().for_each(|c| *c = -*c);
        }
    }

    let highest = curve.iter().fold(f64::MIN, |m, &c| m.max(c));
    // A regular movement matches again after a full period. The first shift
    // that is practically as good as the best one is the delay.
    let best = (1..curve.len() - 1).find(|&i| {
        curve[i] >= highest - 0.01 && curve[i] >= curve[i - 1] && curve[i] >= curve[i + 1]
    })?;
    let delay = (best as f64 + vertex(&curve, best)) * STEP + f64::from(MIN_SHIFT) * STEP;

    // Repeat the search on parts of the window, close to the overall result.
    let reach = (0.08 / STEP) as usize;
    let range = best.saturating_sub(reach)..(best + reach + 1).min(curve.len());
    let mut delays = Vec::with_capacity(PARTS);
    for part in 0..PARTS {
        let (from, to) = (part * n / PARTS, (part + 1) * n / PARTS);
        let part_curve: Vec<f64> = range
            .clone()
            .map(|i| {
                let sums = Sums::of(&a, &b, i as i32 + MIN_SHIFT, from, to);
                if sums.n * 2.0 < (to - from) as f64 {
                    return f64::NAN;
                }
                let c = sums.correlation();
                if either_sign { c.abs() } else { c }
            })
            .collect();
        if part_curve.iter().any(|c| c.is_nan()) {
            continue;
        }
        let top = (0..part_curve.len()).max_by(|&i, &j| part_curve[i].total_cmp(&part_curve[j]))?;
        if part_curve[top] < 0.5 {
            continue;
        }
        let offset = if top > 0 && top + 1 < part_curve.len() {
            vertex(&part_curve, top)
        } else {
            0.0
        };
        delays.push((range.start + top) as f64 * STEP + offset * STEP);
    }
    if delays.len() < 3 {
        return None;
    }
    let count = delays.len() as f64;
    let mean = delays.iter().sum::<f64>() / count;
    let variance = delays.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / (count - 1.0);

    Some(Match {
        delay,
        error: (variance / count).sqrt(),
        correlation: curve[best],
        curve,
    })
}

/// Position of the peak of a parabola through three neighbours, relative to
/// the middle one.
fn vertex(curve: &[f64], i: usize) -> f64 {
    let (l, m, r) = (curve[i - 1], curve[i], curve[i + 1]);
    let bend = l - 2.0 * m + r;
    if bend < 0.0 {
        (0.5 * (l - r) / bend).clamp(-0.5, 0.5)
    } else {
        0.0
    }
}

/// Smoothing width in seconds, matched to the frame rate of the camera.
fn smoothing(samples: &[Sample]) -> f64 {
    (0.8 * frame_interval(samples).unwrap_or(0.033)).clamp(0.018, 0.08)
}

/// Typical time between two samples in seconds.
pub fn frame_interval<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> Option<f64> {
    let times: Vec<f64> = samples.into_iter().map(|s| s.t).collect();
    let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    gaps.get(gaps.len() / 2).copied()
}

/// Speed at every point of the time grid, from a line fitted to the samples
/// nearby. The samples do not have to be evenly spaced, and both movements get
/// exactly the same treatment, so the fit shifts neither against the other.
/// NaN where samples are missing.
fn speeds(samples: &[Sample], start: f64, n: usize, width: f64) -> Vec<f32> {
    let reach = 3.0 * width;
    let mut first = 0;
    (0..n)
        .map(|i| {
            let t = start + i as f64 * STEP;
            while first < samples.len() && samples[first].t < t - reach {
                first += 1;
            }
            let near = samples[first..].iter().take_while(|s| s.t <= t + reach);
            let (mut w, mut wt, mut wx, mut wtt, mut wtx) = (0.0, 0.0, 0.0, 0.0, 0.0);
            let (mut before, mut after) = (0, 0);
            for s in near {
                let d = s.t - t;
                let g = (-0.5 * (d / width).powi(2)).exp();
                w += g;
                wt += g * d;
                wx += g * s.x;
                wtt += g * d * d;
                wtx += g * d * s.x;
                if d <= 0.0 {
                    before += 1;
                } else {
                    after += 1;
                }
            }
            if before == 0 || after == 0 || before + after < 3 {
                return f32::NAN;
            }
            ((w * wtx - wt * wx) / (w * wtt - wt * wt)) as f32
        })
        .collect()
}

#[derive(Default)]
struct Sums {
    n: f64,
    a: f64,
    b: f64,
    aa: f64,
    bb: f64,
    ab: f64,
}

impl Sums {
    /// Pairs b at grid point i with a at grid point i - shift.
    fn of(a: &[f32], b: &[f32], shift: i32, from: usize, to: usize) -> Self {
        let mut s = Self::default();
        let from = from.max(shift.max(0) as usize);
        let to = to.min((a.len() as i32 + shift.min(0)) as usize);
        for i in from..to {
            let (x, y) = (a[(i as i32 - shift) as usize], b[i]);
            if x.is_nan() || y.is_nan() {
                continue;
            }
            let (x, y) = (f64::from(x), f64::from(y));
            s.n += 1.0;
            s.a += x;
            s.b += y;
            s.aa += x * x;
            s.bb += y * y;
            s.ab += x * y;
        }
        s
    }

    fn correlation(&self) -> f64 {
        let covariance = self.n * self.ab - self.a * self.b;
        let variances = (self.n * self.aa - self.a * self.a) * (self.n * self.bb - self.b * self.b);
        if variances > 0.0 {
            covariance / variances.sqrt()
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A movement like that of a hand: not quite regular.
    fn hand(t: f64) -> f64 {
        100.0 * (8.0 * t + 0.6 * (1.3 * t).sin()).sin() + 15.0 * (3.1 * t).sin()
    }

    fn record(f: impl Fn(f64) -> f64, fps: f64) -> Vec<Sample> {
        (0..(10.0 * fps) as usize)
            .map(|i| {
                // Camera time stamps are never perfectly even.
                let t = (i as f64 + 0.3 * (i as f64 * 1.7).sin()) / fps;
                Sample { t, x: f(t) }
            })
            .collect()
    }

    #[test]
    fn finds_known_delays() {
        for fps in [15.0, 30.0, 60.0] {
            for delay in [0.0, 0.021, 0.05, 0.0873, 0.15, 0.3] {
                let mouse = record(hand, fps);
                let cursor = record(|t| 3.0 * hand(t - delay), fps);
                let m = compare(&mouse, &cursor, 0.0, 10.0, false).unwrap();
                assert!(
                    (m.delay - delay).abs() < 0.001,
                    "{fps} fps, {delay} s: {m:?}"
                );
                assert!(m.correlation > 0.99);
            }
        }
    }

    #[test]
    fn survives_drift_and_gaps() {
        let mouse = record(hand, 30.0);
        let mut cursor = record(|t| 3.0 * hand(t - 0.08) + 40.0 * t, 30.0);
        cursor.retain(|s| !(4.0..4.7).contains(&s.t));
        let m = compare(&mouse, &cursor, 0.0, 10.0, false).unwrap();
        assert!((m.delay - 0.08).abs() < 0.001, "{m:?}");
    }

    #[test]
    fn unrelated_movements_do_not_match() {
        let mouse = record(hand, 30.0);
        let other = record(|t| 100.0 * (5.0 * t).sin(), 30.0);
        let good = compare(&mouse, &other, 0.0, 10.0, false).is_some_and(|m| m.correlation > 0.8);
        assert!(!good);
    }
}
