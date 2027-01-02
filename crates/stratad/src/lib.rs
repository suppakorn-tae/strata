//! Local RPCs and wall-clock providers for the Strata daemon.

use std::time::{Duration, SystemTime};

pub mod join_transport;
pub mod store_service;

#[doc(hidden)]
#[allow(dead_code, clippy::large_enum_variant)]
pub mod wire {
    tonic::include_proto!("strata.v1");
}

/// Supplies wall-clock time for timestamps.
pub trait Clock {
    fn now(&self) -> SystemTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Starts at a caller-supplied timestamp and advances only when instructed.
pub struct FakeClock(SystemTime);

impl FakeClock {
    pub fn new(now: SystemTime) -> Self {
        Self(now)
    }

    pub fn advance(&mut self, duration: Duration) {
        self.0 += duration;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_clock_advances_on_command() {
        let start = SystemTime::UNIX_EPOCH;
        let mut clock = FakeClock::new(start);
        assert_eq!(clock.now(), start);

        clock.advance(Duration::from_secs(30));
        assert_eq!(clock.now(), start + Duration::from_secs(30));
        assert_eq!(clock.now(), start + Duration::from_secs(30));
    }
}
