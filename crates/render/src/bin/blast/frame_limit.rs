//! Presentation pacing only. The authoritative simulation keeps its tick rate.
use std::time::{Duration, Instant};

pub struct Limiter {
    period: Option<Duration>,
    previous: Option<Instant>,
    yield_window: Duration,
}

impl Limiter {
    pub fn new(fps: u32) -> Self {
        let period = (fps > 0).then(|| Duration::from_secs_f64(1.0 / f64::from(fps)));
        // A Windows sleep can wake well past a 5 ms frame deadline. Keep
        // most of the wait asleep, then yield to ready threads in a short window.
        let yield_window = period
            .filter(|_| cfg!(windows) && fps >= 200)
            .map_or(Duration::ZERO, |period| {
                (period / 16).min(Duration::from_micros(300))
            });
        Self {
            period,
            previous: None,
            yield_window,
        }
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.previous?
            .checked_add(self.period?)?
            .checked_duration_since(now)
            .filter(|wait| !wait.is_zero())
    }

    pub fn wait(&mut self) {
        let started = Instant::now();
        if let Some(remaining) = self.remaining(started) {
            let sleep = remaining.saturating_sub(self.yield_window);
            if !sleep.is_zero() {
                std::thread::sleep(sleep);
            }
            if !self.yield_window.is_zero() {
                while started.elapsed() < remaining {
                    std::thread::yield_now();
                }
            }
        }
        // Anchor the new deadline to the actual frame start, even after a stall.
        self.previous = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_frame_waits_only_for_the_remaining_five_milliseconds() {
        let start = Instant::now();
        let mut limiter = Limiter::new(200);
        assert_eq!(limiter.remaining(start), None);
        limiter.previous = Some(start);
        assert_eq!(
            limiter.remaining(start + Duration::from_millis(2)),
            Some(Duration::from_millis(3))
        );
        assert_eq!(limiter.remaining(start + Duration::from_millis(5)), None);
        assert_eq!(limiter.remaining(start + Duration::from_millis(50)), None);
        // After a slow frame the next deadline follows the actual new start.
        limiter.previous = Some(start + Duration::from_millis(50));
        assert_eq!(
            limiter.remaining(start + Duration::from_millis(51)),
            Some(Duration::from_millis(4))
        );
    }

    #[test]
    fn explicit_zero_disables_pacing() {
        let start = Instant::now();
        let mut limiter = Limiter::new(0);
        limiter.previous = Some(start);
        assert_eq!(limiter.remaining(start), None);
    }

    #[test]
    fn real_high_refresh_wait_respects_the_cap() {
        let mut limiter = Limiter::new(200);
        limiter.wait();
        for _ in 0..4 {
            let previous = limiter.previous.unwrap();
            limiter.wait();
            assert!(limiter.previous.unwrap() - previous >= Duration::from_millis(5));
        }
    }
}
