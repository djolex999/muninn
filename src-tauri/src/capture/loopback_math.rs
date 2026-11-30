//! Platform-neutral parts of the Windows system tap (`tap_windows.rs`): sample conversion,
//! downmix and the capture timestamp of a WASAPI packet. Kept free of WASAPI so `cargo test`
//! covers them on macOS too; only the WASAPI calls themselves are Windows-only.

/// Packet timestamps further than this from "now" are not trusted (nanoseconds).
const MAX_TIMESTAMP_SKEW_NS: u64 = 2_000_000_000;

/// A QueryPerformanceCounter reading in nanoseconds, rounded to the 100 ns grid first exactly
/// like cpal 0.18.2 (wasapi/stream.rs `now()`), so both tracks land on the same values.
pub fn qpc_to_ns(counter: i64, frequency: i64) -> u64 {
    if counter <= 0 || frequency <= 0 {
        return 0;
    }
    let units_100ns = counter as u128 * 10_000_000 / frequency as u128;
    u64::try_from(units_100ns * 100).unwrap_or(u64::MAX)
}

/// Interleaved little-endian f32 bytes (WASAPI's float layout) to mono by averaging channels.
/// A trailing partial frame is dropped.
pub fn f32le_to_mono(bytes: &[u8], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    let frame_bytes = channels * 4;
    bytes
        .chunks_exact(frame_bytes)
        .map(|frame| {
            let sum: f32 = frame
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .sum();
            sum / channels as f32
        })
        .collect()
}

/// Stream-clock (QPC) nanoseconds of the first frame of a packet.
///
/// WASAPI's `GetBuffer` returns the capture time in 100 ns QPC units, the same clock cpal uses
/// for the microphone's `capture` instant on Windows. When that value is missing (0), flagged
/// with AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, or implausibly far from `now_ns`, the packet is
/// assumed to have just ended: `now - its duration`.
pub fn packet_capture_ns(
    qpc_100ns: u64,
    timestamp_error: bool,
    now_ns: u64,
    frames: usize,
    rate: u32,
) -> u64 {
    let reported = qpc_100ns.saturating_mul(100);
    let plausible = qpc_100ns != 0
        && !timestamp_error
        && reported <= now_ns.saturating_add(MAX_TIMESTAMP_SKEW_NS)
        && reported.saturating_add(MAX_TIMESTAMP_SKEW_NS) >= now_ns;
    if plausible {
        return reported;
    }
    let duration_ns = if rate == 0 {
        0
    } else {
        u64::try_from(frames as u128 * 1_000_000_000 / u128::from(rate)).unwrap_or(u64::MAX)
    };
    now_ns.saturating_sub(duration_ns)
}

/// AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY counts as a glitch except on the first packet after
/// Start, where WASAPI leaves it undefined (device position 0; cpal skips it the same way).
pub fn is_glitch(data_discontinuity: bool, device_position: u64) -> bool {
    data_discontinuity && device_position != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le(samples: &[f32]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn qpc_converts_on_the_100ns_grid() {
        // 10 MHz QPC (common on Windows 10+): one tick is 100 ns.
        assert_eq!(qpc_to_ns(12_345, 10_000_000), 1_234_500);
        // 3 MHz: 1 tick = 333.3 ns, rounded down to 300 ns like cpal.
        assert_eq!(qpc_to_ns(1, 3_000_000), 300);
        assert_eq!(qpc_to_ns(3_000_000, 3_000_000), 1_000_000_000);
        assert_eq!(qpc_to_ns(0, 10_000_000), 0);
        assert_eq!(qpc_to_ns(5, 0), 0);
    }

    #[test]
    fn stereo_bytes_average_to_mono() {
        let bytes = le(&[1.0, 0.0, 0.5, 0.5, -1.0, 1.0]);
        assert_eq!(f32le_to_mono(&bytes, 2), vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn mono_bytes_pass_through_and_partial_frames_drop() {
        let mut bytes = le(&[0.25, -0.75]);
        assert_eq!(f32le_to_mono(&bytes, 1), vec![0.25, -0.75]);
        bytes.extend_from_slice(&[0, 0]); // half a sample
        assert_eq!(f32le_to_mono(&bytes, 1), vec![0.25, -0.75]);
        let stereo_plus_half_frame = le(&[1.0, 1.0, 0.5]);
        assert_eq!(f32le_to_mono(&stereo_plus_half_frame, 2), vec![1.0]);
        assert!(f32le_to_mono(&[], 2).is_empty());
    }

    #[test]
    fn silent_packet_zeros_stay_zero() {
        assert_eq!(f32le_to_mono(&[0u8; 32], 2), vec![0.0; 4]);
    }

    #[test]
    fn reported_timestamp_is_used_when_plausible() {
        let now = 50_000_000_000; // 50 s on the QPC clock
        let qpc = (now - 10_000_000) / 100; // 10 ms ago
        assert_eq!(packet_capture_ns(qpc, false, now, 480, 48_000), now - 10_000_000);
    }

    #[test]
    fn missing_or_flagged_timestamp_falls_back_to_now_minus_duration() {
        let now = 50_000_000_000;
        // 480 frames at 48 kHz = 10 ms.
        assert_eq!(packet_capture_ns(0, false, now, 480, 48_000), now - 10_000_000);
        let qpc = (now - 1_000_000) / 100;
        assert_eq!(packet_capture_ns(qpc, true, now, 480, 48_000), now - 10_000_000);
    }

    #[test]
    fn implausible_timestamp_falls_back() {
        let now = 50_000_000_000;
        let far_past = (now - 10_000_000_000) / 100;
        assert_eq!(packet_capture_ns(far_past, false, now, 480, 48_000), now - 10_000_000);
        let far_future = (now + 10_000_000_000) / 100;
        assert_eq!(packet_capture_ns(far_future, false, now, 480, 48_000), now - 10_000_000);
    }

    #[test]
    fn fallback_never_underflows() {
        assert_eq!(packet_capture_ns(0, false, 1_000, 48_000, 48_000), 0);
        assert_eq!(packet_capture_ns(0, false, 1_000, 480, 0), 1_000);
    }

    #[test]
    fn discontinuity_on_first_packet_is_not_a_glitch() {
        assert!(!is_glitch(true, 0));
        assert!(is_glitch(true, 4800));
        assert!(!is_glitch(false, 4800));
    }

    /// The writer places by timestamp: a packet that arrives after an idle stretch must carry
    /// a timestamp that far ahead, so the gap is padded with silence instead of shrinking time.
    #[test]
    fn packet_after_idle_stretch_keeps_its_real_time() {
        let start = 10_000_000_000;
        let after_idle = start + 3_000_000_000; // 3 s of nothing playing
        let qpc = after_idle / 100;
        assert_eq!(packet_capture_ns(qpc, false, after_idle + 10_000_000, 480, 48_000), after_idle);
    }
}
