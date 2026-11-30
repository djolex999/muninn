//! Which apps hold a microphone on Windows (win5). Declared in `detect.rs` as `mic_windows`.
//!
//! Source: the audio sessions of every ACTIVE capture endpoint (IAudioSessionManager2 through the
//! `wasapi` crate). A session is `Active` while at least one of its streams runs, which is the
//! Windows twin of Core Audio's `kAudioProcessPropertyIsRunningInput`. All endpoints are read, not
//! only the default one, so a headset mic that is not the default still counts.
//!
//! Identity: the session gives a pid. One Toolhelp process snapshot (kernel32) maps every pid to
//! its exe file name and parent pid, without opening the process (works for elevated apps too).
//! The capturing process is often a helper (a browser's audio utility process, a WebView2 child
//! of new Teams), so the parent chain is walked to the first exe `detect::classify` knows. A chain
//! that passes through Muninn's own pid is dropped: our own mic stream and our WebView2 children
//! never count.
//!
//! The pure parts (name normalisation, the chain walk) are built on every platform for tests;
//! only the OS calls are `cfg(windows)`.

use std::collections::{HashMap, HashSet};

use super::{classify, MicUser};

/// Parent hops followed from the capturing process (cycle and runaway guard).
const MAX_DEPTH: usize = 16;

/// One row of the process snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Proc {
    pub parent: u32,
    /// Lowercase exe file name, e.g. `ms-teams.exe`.
    pub exe: String,
}

/// `C:\Program Files\Zoom\bin\Zoom.exe` or `Zoom.exe` -> `zoom.exe`.
pub(super) fn exe_name(raw: &str) -> String {
    raw.rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// A NUL-terminated UTF-16 buffer (Win32 `WCHAR[]`) as a String; bad UTF-16 becomes U+FFFD.
pub(super) fn wide_to_string(wide: &[u16]) -> String {
    let len = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len])
}

/// The mic users behind the capturing pids. `bundle_id` is the exe name of the first process in the
/// parent chain (the capturing one included) that `classify` knows, or the capturing exe when none
/// does (the Detector then ignores it). `pid` stays the capturing process. A chain that reaches
/// `own_pid` is ours and dropped. Pids missing from the snapshot (exited) and pid 0 are skipped.
pub(super) fn mic_users_from(capturing: &[u32], procs: &HashMap<u32, Proc>, own_pid: u32) -> Vec<MicUser> {
    let mut seen = HashSet::new();
    let mut users = Vec::new();
    for &pid in capturing {
        if pid == 0 || !seen.insert(pid) {
            continue;
        }
        let Some(first) = procs.get(&pid) else {
            continue;
        };
        let mut known: Option<&str> = None;
        let mut ours = false;
        let mut visited = HashSet::new();
        let mut cur = pid;
        for _ in 0..MAX_DEPTH {
            if cur == own_pid {
                ours = true;
                break;
            }
            if cur == 0 || !visited.insert(cur) {
                break;
            }
            let Some(p) = procs.get(&cur) else {
                break;
            };
            if known.is_none() && classify(&p.exe).is_some() {
                known = Some(&p.exe);
            }
            cur = p.parent;
        }
        if ours {
            continue;
        }
        let Ok(pid) = i32::try_from(pid) else {
            continue;
        };
        users.push(MicUser {
            bundle_id: known.unwrap_or(&first.exe).to_owned(),
            pid,
        });
    }
    users
}

// ---------- the OS calls ----------

#[cfg(windows)]
pub(super) use os::read_mic_users;

#[cfg(windows)]
mod os {
    use std::cell::Cell;
    use std::collections::HashMap;

    use wasapi::{initialize_mta, DeviceEnumerator, Direction, SessionState};

    use super::{exe_name, mic_users_from, wide_to_string, Proc};
    use crate::detect::MicUser;
    use crate::error::AppError;

    /// CoInitializeEx answer when the thread already has a single-threaded apartment; COM is usable
    /// there as well, so it is not an error for us.
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;
    const MAX_PATH: usize = 260;

    /// `PROCESSENTRY32W` (tlhelp32.h). Fields we never read start with `_`; `dw_size` is only
    /// written (Windows reads it), hence the allow.
    #[repr(C)]
    #[allow(dead_code)]
    struct ProcessEntry32W {
        dw_size: u32,
        _cnt_usage: u32,
        process_id: u32,
        _default_heap_id: usize,
        _module_id: u32,
        _cnt_threads: u32,
        parent_process_id: u32,
        _pri_class_base: i32,
        _flags: u32,
        exe_file: [u16; MAX_PATH],
    }

    // HANDLE is pointer-sized; passing it as isize avoids pointer casts and matches the ABI.
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    struct Snapshot(isize);

    impl Drop for Snapshot {
        fn drop(&mut self) {
            // SAFETY: a valid handle from CreateToolhelp32Snapshot, closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    thread_local! {
        /// COM is initialized once per thread (the detector polls on its own thread) and never
        /// closed: an open initialization only keeps the COM library loaded (wasapi docs).
        static COM_READY: Cell<bool> = const { Cell::new(false) };
    }

    fn ensure_com() -> Result<(), AppError> {
        if COM_READY.get() {
            return Ok(());
        }
        let hr = initialize_mta();
        if hr.is_err() && hr.0 != RPC_E_CHANGED_MODE {
            return Err(AppError::capture(format!(
                "COM init for meeting detection failed: {}",
                hr.message()
            )));
        }
        COM_READY.set(true);
        Ok(())
    }

    /// Pids of the processes with a running stream on any active capture endpoint. An endpoint
    /// that fails mid-read (unplugged) is skipped; only a failing device list is an error.
    fn capturing_pids() -> Result<Vec<u32>, AppError> {
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| AppError::capture(format!("audio device enumerator: {e}")))?;
        let devices = enumerator
            .get_device_collection(Direction::Capture)
            .map_err(|e| AppError::capture(format!("capture device list: {e}")))?;
        let mut pids = Vec::new();
        for device in &devices {
            let Ok(device) = device else { continue };
            let Ok(manager) = device.get_iaudiosessionmanager() else { continue };
            let Ok(sessions) = manager.get_audiosessionenumerator() else { continue };
            for control in &sessions {
                let Ok(control) = control else { continue };
                if !matches!(control.get_state(), Ok(SessionState::Active)) {
                    continue;
                }
                // A session spanning processes reports the creator's pid (AUDCLNT_S_NO_SINGLE_PROCESS).
                if let Ok(pid) = control.get_process_id() {
                    pids.push(pid);
                }
            }
        }
        Ok(pids)
    }

    /// Every running process: pid -> parent pid and exe file name.
    fn process_table() -> Result<HashMap<u32, Proc>, AppError> {
        // SAFETY: plain call; the result is checked before use.
        let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if handle == INVALID_HANDLE_VALUE || handle == 0 {
            return Err(AppError::capture("process snapshot failed"));
        }
        let snapshot = Snapshot(handle);
        let mut entry = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
            _cnt_usage: 0,
            process_id: 0,
            _default_heap_id: 0,
            _module_id: 0,
            _cnt_threads: 0,
            parent_process_id: 0,
            _pri_class_base: 0,
            _flags: 0,
            exe_file: [0; MAX_PATH],
        };
        let mut procs = HashMap::new();
        // SAFETY: `entry` is a writable PROCESSENTRY32W with dwSize set, as both calls require.
        let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
        if !more {
            return Err(AppError::capture("process snapshot is empty"));
        }
        while more {
            procs.insert(
                entry.process_id,
                Proc {
                    parent: entry.parent_process_id,
                    exe: exe_name(&wide_to_string(&entry.exe_file)),
                },
            );
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
        }
        Ok(procs)
    }

    /// Apps with a running capture stream right now. Needs no permission (the session list is not
    /// behind the microphone privacy switch). The snapshot is taken only when something captures.
    pub fn read_mic_users() -> Result<Vec<MicUser>, AppError> {
        ensure_com()?;
        let pids = capturing_pids()?;
        if pids.is_empty() {
            return Ok(Vec::new());
        }
        let procs = process_table()?;
        Ok(mic_users_from(&pids, &procs, std::process::id()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u32 = 500;

    fn table(rows: &[(u32, u32, &str)]) -> HashMap<u32, Proc> {
        rows.iter()
            .map(|(pid, parent, exe)| {
                (
                    *pid,
                    Proc {
                        parent: *parent,
                        exe: (*exe).to_owned(),
                    },
                )
            })
            .collect()
    }

    /// A desktop with Muninn, Zoom, new Teams (WebView2 child), Chrome (audio utility child),
    /// and an unknown recorder.
    fn desktop() -> HashMap<u32, Proc> {
        table(&[
            (4, 0, "system"),
            (100, 4, "explorer.exe"),
            (OWN, 100, "muninn.exe"),
            (501, OWN, "msedgewebview2.exe"),
            (502, 501, "msedgewebview2.exe"),
            (600, 100, "zoom.exe"),
            (700, 100, "ms-teams.exe"),
            (701, 700, "msedgewebview2.exe"),
            (702, 701, "msedgewebview2.exe"),
            (800, 100, "chrome.exe"),
            (801, 800, "chrome.exe"),
            (900, 100, "audacity.exe"),
        ])
    }

    fn user(bundle: &str, pid: i32) -> MicUser {
        MicUser {
            bundle_id: bundle.to_owned(),
            pid,
        }
    }

    #[test]
    fn exe_names_are_the_lowercase_file_name() {
        assert_eq!(exe_name(r"C:\Program Files\Zoom\bin\Zoom.exe"), "zoom.exe");
        assert_eq!(exe_name("Zoom.exe"), "zoom.exe");
        assert_eq!(exe_name(" ms-teams.exe "), "ms-teams.exe");
        assert_eq!(exe_name("C:/tools/Slack.EXE"), "slack.exe");
        assert_eq!(exe_name(""), "");
    }

    #[test]
    fn wide_strings_stop_at_the_first_nul() {
        let mut buf = [0_u16; 16];
        for (i, c) in "Zoom.exe".encode_utf16().enumerate() {
            buf[i] = c;
        }
        assert_eq!(wide_to_string(&buf), "Zoom.exe");
        // No NUL at all: the whole buffer.
        let full: Vec<u16> = "ab".encode_utf16().collect();
        assert_eq!(wide_to_string(&full), "ab");
        // A lone surrogate does not fail the read.
        assert_eq!(wide_to_string(&[0xD800, b'x'.into(), 0]), "\u{FFFD}x");
    }

    #[test]
    fn a_known_app_capturing_itself_is_named_by_its_exe() {
        assert_eq!(mic_users_from(&[600], &desktop(), OWN), [user("zoom.exe", 600)]);
    }

    #[test]
    fn a_helper_process_is_named_after_the_first_known_ancestor() {
        // Chrome's audio utility process is chrome.exe itself; Teams captures in a WebView2 child.
        assert_eq!(mic_users_from(&[801], &desktop(), OWN), [user("chrome.exe", 801)]);
        assert_eq!(mic_users_from(&[702], &desktop(), OWN), [user("ms-teams.exe", 702)]);
    }

    #[test]
    fn muninn_and_its_webview_children_never_count() {
        assert!(mic_users_from(&[OWN, 501, 502], &desktop(), OWN).is_empty());
    }

    #[test]
    fn an_unknown_app_keeps_its_own_name_and_the_detector_ignores_it() {
        let users = mic_users_from(&[900], &desktop(), OWN);
        assert_eq!(users, [user("audacity.exe", 900)]);
        assert_eq!(classify(&users[0].bundle_id), None);
    }

    #[test]
    fn missing_zero_and_repeated_pids_are_skipped() {
        let users = mic_users_from(&[0, 12345, 600, 600], &desktop(), OWN);
        assert_eq!(users, [user("zoom.exe", 600)]);
    }

    #[test]
    fn a_parent_cycle_or_a_very_deep_chain_ends() {
        let cycle = table(&[(10, 11, "a.exe"), (11, 10, "b.exe")]);
        assert_eq!(mic_users_from(&[10], &cycle, OWN), [user("a.exe", 10)]);
        // Muninn 20 hops up is beyond the walk: the process counts as someone else's.
        let mut deep: Vec<(u32, u32, &str)> = (1..=20).map(|i| (1000 + i, 1000 + i + 1, "x.exe")).collect();
        deep.push((1021, OWN, "x.exe"));
        let deep = table(&deep);
        assert_eq!(mic_users_from(&[1001], &deep, OWN), [user("x.exe", 1001)]);
    }

    #[test]
    fn the_detector_asks_about_teams_behind_a_webview_but_not_about_muninn() {
        let mut d = super::super::Detector::new(i32::try_from(OWN).unwrap_or(-1));
        let users = mic_users_from(&[702, 502, OWN], &desktop(), OWN);
        let mut prompts = Vec::new();
        for t in (0..=12).step_by(3) {
            if let Some(p) = d.step(t, &users, &[], true, false) {
                prompts.push(p);
            }
        }
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].body, "Teams is using your mic.");
    }
}
