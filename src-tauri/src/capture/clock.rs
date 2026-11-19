//! One timeline for both tracks.
//!
//! On CoreAudio every stream timestamp is `mach_absolute_time` in nanoseconds, so the mic and the
//! system tap share a clock. We pair the first callback's stream time with `Instant::now()` to
//! learn where the session start (`start`) sits on that clock, and to place the stop moment.

use std::sync::OnceLock;
use std::time::Instant;

#[derive(Clone, Copy)]
struct Anchor {
    /// Stream-clock nanoseconds of the first callback seen by any track.
    stream_ns: u64,
    /// Nanoseconds between session start and that callback.
    since_start_ns: u64,
}

pub struct SessionClock {
    start: Instant,
    anchor: OnceLock<Anchor>,
}

impl SessionClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            anchor: OnceLock::new(),
        }
    }

    /// Called from audio callbacks: the first call fixes the anchor. No allocation.
    pub fn anchor_at(&self, callback_stream_ns: u64) {
        self.anchor.get_or_init(|| Anchor {
            stream_ns: callback_stream_ns,
            since_start_ns: u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX),
        });
    }

    /// Test helper: fix the anchor exactly, so tests do not depend on real elapsed time
    /// (a loaded machine delayed `anchor_at` and made the timeline tests flaky).
    #[cfg(test)]
    pub fn anchor_exact(&self, stream_ns: u64, since_start_ns: u64) {
        let _ = self.anchor.set(Anchor {
            stream_ns,
            since_start_ns,
        });
    }

    /// Nanoseconds since session start for a stream-clock instant, clamped at 0
    /// (capture time can precede the first callback by the device latency).
    pub fn rel_ns(&self, stream_ns: u64) -> u64 {
        let Some(a) = self.anchor.get() else {
            return 0;
        };
        let rel = i128::from(stream_ns) - i128::from(a.stream_ns) + i128::from(a.since_start_ns);
        u64::try_from(rel.max(0)).unwrap_or(0)
    }

    pub fn elapsed_ns(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    pub fn elapsed_ms(&self) -> u32 {
        u32::try_from(self.start.elapsed().as_millis()).unwrap_or(u32::MAX)
    }
}
