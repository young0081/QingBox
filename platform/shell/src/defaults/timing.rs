use std::time::Duration;

/// Keep measurements local to one batch. Never count time the user spends
/// deciding in the manual picker as Windows response time.
#[derive(Default)]
pub(super) struct Timing {
    response_ms: u64,
}

impl Timing {
    pub fn observe(&mut self, elapsed: Duration) {
        let ms = elapsed.as_millis().min(6_000) as u64;
        // React immediately to a slowdown, then decay gradually on fast machines.
        self.response_ms = ms.max(self.response_ms * 3 / 4);
    }

    pub fn timeout(&self, minimum_ms: u64) -> Duration {
        Duration::from_millis((minimum_ms + self.response_ms * 2).min(20_000))
    }

    pub fn settle(&self) -> Duration {
        // Windows may return focus before the new default can be queried safely.
        Duration::from_millis((self.response_ms / 2).clamp(900, 2_500))
    }

    pub fn poll(&self) -> Duration {
        Duration::from_millis((self.response_ms / 18).clamp(50, 150))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapts_to_slow_open_and_recovers_without_shortening_the_write_barrier() {
        let mut timing = Timing::default();
        assert_eq!(timing.settle(), Duration::from_millis(900));
        timing.observe(Duration::from_secs(5));
        assert_eq!(timing.timeout(5_000), Duration::from_secs(15));
        assert_eq!(timing.settle(), Duration::from_millis(2500));
        assert_eq!(timing.poll(), Duration::from_millis(150));
        timing.observe(Duration::MAX);
        assert_eq!(timing.timeout(15_000), Duration::from_secs(20));
        for _ in 0..10 {
            timing.observe(Duration::from_millis(200));
        }
        assert_eq!(timing.settle(), Duration::from_millis(900));
        assert!(timing.timeout(5_000) < Duration::from_secs(6));
    }
}
