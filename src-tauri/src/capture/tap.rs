//! System audio ("Oni") via a global Core Audio process tap and our own IOProc.
//!
//! Why not cpal's loopback (lesson L1 and the 2026-11-18 AirPods test): cpal binds the tap to the
//! output device chosen at start, so switching to AirPods silenced the track; and cpal only uses
//! loopback for devices WITHOUT input channels, so a headset (input + output on one device) would
//! record its microphone instead of system audio. A global tap follows whatever output is active.
//!
//! Flow: global mono tap -> private aggregate device holding the tap -> IOProc on the aggregate.
//! macOS asks for "System Audio Recording" permission when the aggregate starts.

use std::ffi::{c_void, CStr};
use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_audio::{
    kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioEndPointDeviceIsPrivateKey,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey, kAudioTapPropertyFormat,
    AudioConvertHostTimeToNanos, AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID,
    AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice,
    AudioHardwareCreateProcessTap, AudioHardwareDestroyAggregateDevice,
    AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData, AudioObjectID,
    AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
};
use objc2_core_audio_types::{
    kAudioFormatFlagIsFloat, AudioBuffer, AudioBufferList, AudioStreamBasicDescription,
    AudioTimeStamp,
};
use objc2_core_foundation::{
    kCFAllocatorDefault, kCFTypeArrayCallBacks, kCFTypeDictionaryKeyCallBacks,
    kCFTypeDictionaryValueCallBacks, CFArray, CFDictionary, CFMutableDictionary, CFRetained,
    CFString,
};
use objc2_foundation::{NSArray, NSNumber, NSString};

use super::clock::SessionClock;
use super::input::TrackShared;
use super::writer::{Chunk, Msg};
use crate::error::AppError;

fn check(status: i32, what: &str) -> Result<(), AppError> {
    if status == 0 {
        Ok(())
    } else {
        Err(AppError::capture(format!(
            "{what} failed (OSStatus {status})"
        )))
    }
}

/// Mix whatever buffer layout the tap delivers down to mono f32: either one interleaved buffer
/// or several (non-interleaved) buffers, each with its own channel count.
pub fn downmix(buffers: &[AudioBuffer]) -> Vec<f32> {
    let mut views: Vec<(&[f32], usize)> = Vec::with_capacity(buffers.len());
    for b in buffers {
        if b.mData.is_null() {
            continue;
        }
        let channels = (b.mNumberChannels as usize).max(1);
        let samples = b.mDataByteSize as usize / std::mem::size_of::<f32>();
        // SAFETY: CoreAudio guarantees mData points at mDataByteSize bytes for this IO cycle.
        let data = unsafe { std::slice::from_raw_parts(b.mData as *const f32, samples) };
        views.push((data, channels));
    }
    let Some(frames) = views.iter().map(|(d, c)| d.len() / c).min() else {
        return Vec::new();
    };
    let total_channels: usize = views.iter().map(|(_, c)| c).sum();
    (0..frames)
        .map(|j| {
            let sum: f32 = views
                .iter()
                .map(|(d, c)| d[j * c..j * c + c].iter().sum::<f32>())
                .sum();
            sum / total_channels as f32
        })
        .collect()
}

struct CallbackCtx {
    tx: Sender<Msg>,
    clock: Arc<SessionClock>,
    shared: Arc<TrackShared>,
}

unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID,
    now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: `client` is the CallbackCtx we passed to AudioDeviceCreateIOProcID and keep alive
    // until the IOProc is destroyed; the pointers from CoreAudio are valid for this call.
    let ctx = unsafe { &*(client as *const CallbackCtx) };
    let list = unsafe { input.as_ref() };
    let count = list.mNumberBuffers as usize;
    if count == 0 {
        return 0;
    }
    let buffers = unsafe { std::slice::from_raw_parts(list.mBuffers.as_ptr(), count) };
    let (now_ts, input_ts) = unsafe { (now.as_ref(), input_time.as_ref()) };

    ctx.clock
        .anchor_at(unsafe { AudioConvertHostTimeToNanos(now_ts.mHostTime) });
    let capture_host = if input_ts.mHostTime != 0 {
        input_ts.mHostTime
    } else {
        now_ts.mHostTime
    };
    let capture_ns = unsafe { AudioConvertHostTimeToNanos(capture_host) };

    let frames = downmix(buffers);
    if frames.is_empty() {
        return 0;
    }
    let peak = frames.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
    ctx.shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    ctx.shared
        .last_callback_ms
        .store(ctx.clock.elapsed_ms().max(1), Ordering::Relaxed);
    let _ = ctx.tx.send(Msg::Chunk(Chunk { capture_ns, frames }));
    0
}

pub struct SystemTap {
    tap_id: AudioObjectID,
    aggregate_id: AudioObjectID,
    started: Option<Started>,
}

struct Started {
    proc_id: AudioDeviceIOProcID,
    ctx: *mut CallbackCtx,
}

impl SystemTap {
    /// Create the tap and its private aggregate device (does not start audio yet).
    pub fn new() -> Result<Self, AppError> {
        let pid = std::process::id();
        // Empty exclusion list: tap every process's output, on whichever device is active.
        let excluded = NSArray::<NSNumber>::new();
        let desc = unsafe {
            CATapDescription::initMonoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &excluded,
            )
        };
        unsafe {
            desc.setMuteBehavior(CATapMuteBehavior::Unmuted); // others still hear it normally
            desc.setName(&NSString::from_str(&format!("Muninn system tap {pid}")));
            desc.setPrivate(true);
        }

        let mut tap_id: MaybeUninit<AudioObjectID> = MaybeUninit::uninit();
        let status = unsafe { AudioHardwareCreateProcessTap(Some(desc.as_ref()), tap_id.as_mut_ptr()) };
        check(status, "create process tap")?;
        let tap_id = unsafe { tap_id.assume_init() };

        let tap_uid = unsafe { desc.UUID().UUIDString() };
        let props = create_audio_aggregate_device_properties(
            tap_uid,
            &format!("rs.muninn.SystemTapAggregate.{pid}"),
            &format!("Muninn system tap {pid}"),
        );
        let mut aggregate_id: AudioObjectID = 0;
        let status =
            unsafe { AudioHardwareCreateAggregateDevice(props.as_ref(), NonNull::from(&mut aggregate_id)) };
        if let Err(e) = check(status, "create aggregate device") {
            unsafe { AudioHardwareDestroyProcessTap(tap_id) };
            return Err(e);
        }
        let tap = Self {
            tap_id,
            aggregate_id,
            started: None,
        };
        // Fail early if the tap is not float32 (the downmix assumes it).
        tap.format()?;
        Ok(tap)
    }

    fn format(&self) -> Result<AudioStreamBasicDescription, AppError> {
        let address = AudioObjectPropertyAddress {
            mSelector: kAudioTapPropertyFormat,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut asbd = MaybeUninit::<AudioStreamBasicDescription>::uninit();
        let mut size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                self.tap_id,
                NonNull::from(&address),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::new_unchecked(asbd.as_mut_ptr()).cast(),
            )
        };
        check(status, "read tap format")?;
        let asbd = unsafe { asbd.assume_init() };
        if asbd.mFormatFlags & kAudioFormatFlagIsFloat == 0 || asbd.mBitsPerChannel != 32 {
            return Err(AppError::capture(format!(
                "unexpected tap format: flags {:#x}, {} bits",
                asbd.mFormatFlags, asbd.mBitsPerChannel
            )));
        }
        Ok(asbd)
    }

    /// Sample rate of the tap now. May change when the output device changes; the recorder
    /// polls this and tells the writer.
    pub fn rate(&self) -> Result<u32, AppError> {
        Ok(self.format()?.mSampleRate.round() as u32)
    }

    pub fn start(
        &mut self,
        tx: Sender<Msg>,
        clock: Arc<SessionClock>,
        shared: Arc<TrackShared>,
    ) -> Result<(), AppError> {
        let ctx = Box::into_raw(Box::new(CallbackCtx { tx, clock, shared }));
        let mut proc_id: AudioDeviceIOProcID = None;
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                self.aggregate_id,
                Some(io_proc),
                ctx.cast(),
                NonNull::from(&mut proc_id),
            )
        };
        if let Err(e) = check(status, "create IOProc") {
            drop(unsafe { Box::from_raw(ctx) });
            return Err(e);
        }
        // The permission dialog appears here the first time.
        let status = unsafe { AudioDeviceStart(self.aggregate_id, proc_id) };
        if let Err(e) = check(status, "start system tap") {
            unsafe { AudioDeviceDestroyIOProcID(self.aggregate_id, proc_id) };
            drop(unsafe { Box::from_raw(ctx) });
            return Err(e);
        }
        self.started = Some(Started { proc_id, ctx });
        Ok(())
    }
}

impl Drop for SystemTap {
    fn drop(&mut self) {
        // Statuses are ignored: nothing useful to do about a failed teardown in Drop.
        unsafe {
            if let Some(s) = self.started.take() {
                AudioDeviceStop(self.aggregate_id, s.proc_id);
                AudioDeviceDestroyIOProcID(self.aggregate_id, s.proc_id);
                drop(Box::from_raw(s.ctx)); // no callbacks can run after the IOProc is destroyed
            }
            AudioHardwareDestroyAggregateDevice(self.aggregate_id);
            AudioHardwareDestroyProcessTap(self.tap_id);
        }
    }
}

// Adapted from cpal 0.18.2 (loopback.rs, Apache-2.0): the private aggregate device that holds
// the tap. cpal credits MiniMeters as the original recipe.
fn to_cfstring(cstr: &'static CStr) -> CFRetained<CFString> {
    unsafe {
        CFString::with_c_string(
            kCFAllocatorDefault,
            cstr.as_ptr(),
            0x08000100, /* UTF8 */
        )
    }
    .unwrap()
}

/// Rust reimplementation of the following:
/// ```c
/// tap_uid = [[tap_description UUID] UUIDString];
/// taps = @[
///     @{
///         @kAudioSubTapUIDKey : (NSString*)tap_uid,
///         @kAudioSubTapDriftCompensationKey : @YES,
///     },
/// ];
///
/// aggregate_device_properties = @{
///     @kAudioAggregateDeviceNameKey : @"MiniMetersAggregateDevice",
///     @kAudioAggregateDeviceUIDKey :
///         @"com.josephlyncheski.MiniMetersAggregateDevice",
///     @kAudioAggregateDeviceTapListKey : taps,
///     @kAudioAggregateDeviceTapAutoStartKey : @YES,
///     @kAudioAggregateDeviceIsPrivateKey : @YES,
/// };
/// ```
fn create_audio_aggregate_device_properties(
    tap_uid: Retained<NSString>,
    agg_uid: &str,
    agg_name: &str,
) -> CFRetained<CFDictionary> {
    let tap_inner = unsafe {
        let dict = CFMutableDictionary::new(
            kCFAllocatorDefault,
            2,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
        .unwrap();

        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioSubTapUIDKey) as *const _ as *const c_void,
            &*tap_uid as *const _ as *const c_void,
        );
        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioSubTapDriftCompensationKey) as *const _ as *const c_void,
            &*NSNumber::initWithBool(NSNumber::alloc(), true) as *const _ as *const c_void,
        );

        dict
    };
    let _taps_list = [tap_inner];
    let taps = unsafe {
        CFArray::new(
            kCFAllocatorDefault,
            _taps_list.as_ptr() as *mut *const c_void,
            _taps_list.len() as _,
            &kCFTypeArrayCallBacks,
        )
        .unwrap()
    };
    let aggregate_dev_properties = unsafe {
        let dict = CFMutableDictionary::new(
            kCFAllocatorDefault,
            5,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
        .unwrap();

        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioAggregateDeviceNameKey) as *const _ as *const c_void,
            &*CFString::from_str(agg_name) as *const _ as *const c_void,
        );
        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioAggregateDeviceUIDKey) as *const _ as *const c_void,
            &*CFString::from_str(agg_uid) as *const _ as *const c_void,
        );
        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioAggregateDeviceTapListKey) as *const _ as *const c_void,
            &*taps as *const _ as *const c_void,
        );
        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioAggregateDeviceTapAutoStartKey) as *const _ as *const c_void,
            &*NSNumber::initWithBool(NSNumber::alloc(), true) as *const _ as *const c_void,
        );
        CFMutableDictionary::set_value(
            Some(dict.as_ref()),
            &*to_cfstring(kAudioEndPointDeviceIsPrivateKey) as *const _ as *const c_void,
            &*NSNumber::initWithBool(NSNumber::alloc(), true) as *const _ as *const c_void,
        );

        CFRetained::cast_unchecked::<CFDictionary>(dict)
    };

    aggregate_dev_properties
}


#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(channels: u32, data: &mut [f32]) -> AudioBuffer {
        AudioBuffer {
            mNumberChannels: channels,
            mDataByteSize: std::mem::size_of_val(data) as u32,
            mData: data.as_mut_ptr().cast(),
        }
    }

    #[test]
    fn downmix_mono_passthrough() {
        let mut d = [0.1_f32, 0.2, 0.3];
        assert_eq!(downmix(&[buffer(1, &mut d)]), vec![0.1, 0.2, 0.3]);
    }

    #[test]
    fn downmix_interleaved_stereo_averages_pairs() {
        let mut d = [1.0_f32, 0.0, 0.5, 0.5, -1.0, 1.0];
        assert_eq!(downmix(&[buffer(2, &mut d)]), vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn downmix_non_interleaved_averages_across_buffers() {
        let mut l = [1.0_f32, 1.0];
        let mut r = [0.0_f32, 0.5];
        assert_eq!(downmix(&[buffer(1, &mut l), buffer(1, &mut r)]), vec![0.5, 0.75]);
    }

    #[test]
    fn downmix_ignores_null_and_empty() {
        assert!(downmix(&[]).is_empty());
        let null = AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: 16,
            mData: std::ptr::null_mut(),
        };
        assert!(downmix(&[null]).is_empty());
    }
}
