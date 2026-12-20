//! Sample statistics of the performance harness.
use serde_json::{Value, json};

/// Fewest samples a p95 is judged on: below this the nearest-rank p95 is just the maximum.
pub const MIN_SAMPLES: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub min: f64,
    pub mean: f64,
    pub p5: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// Nearest-rank percentile of ascending `sorted`: the smallest sample with at least `p`% of the
/// samples at or below it. Always an observed value, never an interpolated one.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() || !(0.0..=100.0).contains(&p) {
        return None;
    }
    let rank = (p * sorted.len() as f64 / 100.0).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

/// Summary of `samples`, or `None` when there are none or one is not finite (a broken
/// measurement must not turn into a number).
pub fn summarize(samples: &[f64]) -> Option<Summary> {
    if samples.is_empty() || samples.iter().any(|x| !x.is_finite()) {
        return None;
    }
    let mut s = samples.to_vec();
    s.sort_by(f64::total_cmp);
    let at = |p| percentile(&s, p).expect("not empty");
    Some(Summary {
        n: s.len(),
        min: s[0],
        mean: s.iter().sum::<f64>() / s.len() as f64,
        p5: at(5.0),
        p50: at(50.0),
        p95: at(95.0),
        p99: at(99.0),
        max: s[s.len() - 1],
    })
}

impl Summary {
    pub fn to_json(&self) -> Value {
        let r = |x: f64| (x * 1000.0).round() / 1000.0;
        json!({"n": self.n, "min": r(self.min), "mean": r(self.mean), "p5": r(self.p5),
            "p50": r(self.p50), "p95": r(self.p95), "p99": r(self.p99), "max": r(self.max)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_nearest_rank_observed_values() {
        let s: Vec<f64> = (1..=100).map(f64::from).collect();
        for (p, want) in [
            (0.0, 1.0),
            (5.0, 5.0),
            (50.0, 50.0),
            (95.0, 95.0),
            (99.0, 99.0),
            (100.0, 100.0),
        ] {
            assert_eq!(percentile(&s, p), Some(want), "p{p}");
        }
        // 20 samples: p95 is the 19th, so one outlier in 20 does not decide it, two do.
        let mut s = vec![1.0; 19];
        s.push(9.0);
        assert_eq!(percentile(&s, 95.0), Some(1.0));
        s[18] = 8.0;
        assert_eq!(percentile(&s, 95.0), Some(8.0));
        assert_eq!(percentile(&[7.0], 95.0), Some(7.0));
        assert_eq!(percentile(&[], 50.0), None);
        assert_eq!(percentile(&[1.0], 101.0), None);
    }

    #[test]
    fn summary_sorts_its_input_and_rejects_broken_samples() {
        let s = summarize(&[3.0, 1.0, 2.0]).unwrap();
        assert_eq!((s.n, s.min, s.p50, s.max, s.mean), (3, 1.0, 2.0, 3.0, 2.0));
        assert_eq!(summarize(&[]), None);
        assert_eq!(summarize(&[1.0, f64::NAN]), None);
        assert_eq!(summarize(&[1.0, f64::INFINITY]), None);
    }
}
