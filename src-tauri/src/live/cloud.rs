//! The cloud live transcript (spec 2026-11-25): one Speechmatics WebSocket session per track,
//! fed from the growing WAVs, on its own thread and runtime so Stop never waits on the network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use super::speechmatics::{end_message, parse, start_message, Joined, LineJoiner, Msg};
use super::tail::WavTail;
use super::worker::{Emitted, LiveBuffer, LiveLineExtended, LivePartial};
use crate::error::AppError;
use crate::transcribe::Language;

/// New audio is sent this often (spec: about 100 ms).
const SEND_EVERY: Duration = Duration::from_millis(100);
/// Connecting plus `RecognitionStarted` must happen within this.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// After `EndOfStream`, finals are awaited this long at most.
const END_WAIT: Duration = Duration::from_secs(2);
/// Stop is checked this often while waiting on the network.
const STOP_POLL: Duration = Duration::from_millis(20);
/// Speechmatics acknowledges every audio frame (`AudioAdded`). Nothing at all from it for this
/// long while audio is being sent means the network died silently (no FIN/RST): fall back.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);
/// One audio frame (about 100 ms) must be handed to the socket within this.
const SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// `EndOfStream` and the close handshake get this long each.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const RATE: f64 = 16_000.0;

/// Everything a cloud run needs from the outside. `key` is called on the cloud thread, never on
/// the recording-start path (a Keychain prompt must not delay a recording).
pub struct CloudHooks {
    pub me: PathBuf,
    pub them: PathBuf,
    pub url: String,
    pub key: Box<dyn FnOnce() -> Result<Option<String>, AppError> + Send>,
    pub lang: Language,
    pub emit: Arc<dyn Fn(Emitted) + Send + Sync>,
    /// Called at most once, with a reason that never contains the key.
    pub on_fail: Box<dyn FnOnce(String) + Send>,
    /// Lines already shown (after a switch), kept in place; `None` starts empty.
    pub buffer: Option<LiveBuffer>,
}

pub struct CloudHandle {
    stop: Arc<AtomicBool>,
    buffer: LiveBuffer,
    /// Milliseconds of audio streamed, both tracks together.
    streamed_ms: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl CloudHandle {
    pub fn buffer(&self) -> LiveBuffer {
        self.buffer.clone()
    }

    pub fn signal(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn stop(self) {
        drop(self);
    }

    /// Seconds of audio sent (both tracks), for the cost line.
    pub fn streamed_seconds(&self) -> f64 {
        self.streamed_ms.load(Ordering::SeqCst) as f64 / 1000.0
    }
}

impl Drop for CloudHandle {
    /// Ends both sessions (EndOfStream, a short wait for finals) and waits for the thread.
    fn drop(&mut self) {
        self.signal();
        if let Some(t) = self.thread.take() {
            if t.join().is_err() {
                eprintln!("cloud live transcript thread panicked");
            }
        }
    }
}

/// Chooses rustls's crypto backend for the process. Muninn's dependencies compile in two
/// (aws-lc-rs and ring), and with two and none chosen `ClientConfig::builder()` (which
/// tokio-tungstenite calls for `wss://`) panics. Idempotent; other TLS users (reqwest) bring their
/// own config and are unaffected.
pub fn ensure_tls() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Err only means a default is already installed, which is all we need.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// `on_fail`, callable once from wherever the failure is seen (the thread, its spawn, a panic).
type FailOnce = Arc<std::sync::Mutex<Option<Box<dyn FnOnce(String) + Send>>>>;

fn fire(fail: &FailOnce, reason: String) {
    let f = fail.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(f) = f {
        f(reason);
    }
}

pub fn spawn_cloud(mut hooks: CloudHooks) -> CloudHandle {
    ensure_tls();
    // `on_fail` lives outside the thread, so a thread that cannot start still reports.
    let on_fail = std::mem::replace(&mut hooks.on_fail, Box::new(|_| {}));
    let stop = Arc::new(AtomicBool::new(false));
    let buffer = hooks.buffer.clone().unwrap_or_default();
    let streamed_ms = Arc::new(AtomicU64::new(0));
    let fail: FailOnce = Arc::new(std::sync::Mutex::new(Some(on_fail)));
    let (s, b, ms, f) = (Arc::clone(&stop), buffer.clone(), Arc::clone(&streamed_ms), Arc::clone(&fail));
    let spawned = std::thread::Builder::new().name("live-cloud".to_owned()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => return fire(&f, format!("could not start the cloud runtime: {e}")),
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.block_on(run(hooks, s, b, ms, Arc::clone(&f)))));
        // A name lookup or other blocking task stuck on a dead network must not hold the thread.
        rt.shutdown_background();
        if outcome.is_err() {
            fire(&f, "the cloud transcript crashed".to_owned());
        }
    });
    let thread = match spawned {
        Ok(t) => Some(t),
        Err(e) => {
            fire(&fail, format!("could not start the cloud transcript thread: {e}"));
            None
        }
    };
    CloudHandle { stop, buffer, streamed_ms, thread }
}

struct Shared {
    stop: Arc<AtomicBool>,
    /// Set when one session fails, so the other ends too.
    failed: AtomicBool,
    buffer: LiveBuffer,
    streamed_ms: Arc<AtomicU64>,
    emit: Arc<dyn Fn(Emitted) + Send + Sync>,
}

impl Shared {
    fn done(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || self.failed.load(Ordering::SeqCst)
    }
}

async fn run(h: CloudHooks, stop: Arc<AtomicBool>, buffer: LiveBuffer, streamed_ms: Arc<AtomicU64>, fail: FailOnce) {
    let key = match (h.key)() {
        Ok(Some(k)) if !k.trim().is_empty() => k.trim().to_owned(),
        Ok(_) => return fire(&fail, "no Speechmatics key in Settings".to_owned()),
        Err(e) => return fire(&fail, format!("the Speechmatics key could not be read: {e}")),
    };
    let Some(start) = start_message(h.lang) else {
        return fire(&fail, "Cloud needs Serbian or English in Settings".to_owned());
    };
    let shared = Shared { stop, failed: AtomicBool::new(false), buffer, streamed_ms, emit: h.emit };
    let (a, b) = tokio::join!(
        session(&h.url, &key, &start, "Ja", &h.me, &shared),
        session(&h.url, &key, &start, "Oni", &h.them, &shared),
    );
    if let Some(reason) = a.err().or(b.err()) {
        fire(&fail, reason);
    }
}

/// Resolves once Stop is asked for or the other session failed.
async fn ended(shared: &Shared) {
    while !shared.done() {
        tokio::time::sleep(STOP_POLL).await;
    }
}

fn ms(seconds: f64) -> u32 {
    (seconds * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// One track. `Err` only for a failure (never for Stop); the reason never contains the key.
async fn session(url: &str, key: &str, start: &str, speaker: &str, wav: &Path, shared: &Shared) -> Result<(), String> {
    let result = session_inner(url, key, start, speaker, wav, shared).await;
    if result.is_err() && !shared.stop.load(Ordering::SeqCst) {
        shared.failed.store(true, Ordering::SeqCst);
        return result;
    }
    Ok(())
}

async fn session_inner(url: &str, key: &str, start: &str, speaker: &str, wav: &Path, shared: &Shared) -> Result<(), String> {
    // Start at the live edge: a cloud run that begins late (switched on, or a fallback) does not
    // send the backlog. Times from Speechmatics are relative to this point.
    let mut tail = WavTail::new(wav.to_path_buf());
    tail.skip_to_end().map_err(|e| e.to_string())?;
    let offset_s = tail.read_samples() as f64 / RATE;

    let mut request = url.into_client_request().map_err(|e| format!("bad Speechmatics URL: {e}"))?;
    let auth = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| "the Speechmatics key has characters a header cannot carry".to_owned())?;
    request.headers_mut().insert("Authorization", auth);

    let connect = async {
        let (ws, _) = tokio_tungstenite::connect_async(request).await.map_err(|e| format!("could not connect to Speechmatics: {e}"))?;
        let (mut write, mut read) = ws.split();
        write.send(Message::text(start.to_owned())).await.map_err(|e| format!("Speechmatics: {e}"))?;
        loop {
            match read.next().await {
                Some(Ok(Message::Text(t))) => match parse(&t) {
                    Msg::Started => return Ok((write, read)),
                    Msg::Error(reason) => return Err(format!("Speechmatics: {reason}")),
                    _ => {}
                },
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("Speechmatics: {e}")),
                None => return Err("Speechmatics closed the connection before starting".to_owned()),
            }
        }
    };
    let (mut write, mut read) = tokio::select! {
        r = tokio::time::timeout(START_TIMEOUT, connect) => match r {
            Ok(r) => r?,
            Err(_) => return Err("Speechmatics did not answer within 10 s".to_owned()),
        },
        () = ended(shared) => return Ok(()),
    };

    let mut joiner = LineJoiner::new(speaker);
    let mut frames: u64 = 0;
    let mut last_heard = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(SEND_EVERY);
    let handle = |raw: &str, joiner: &mut LineJoiner| -> Result<bool, String> {
        match parse(raw) {
            // An empty partial is sent on too: it clears the grey row in the drawer.
            Msg::Partial { start_s, text, .. } => {
                (shared.emit)(Emitted::Partial(LivePartial { speaker: speaker.to_owned(), start_ms: ms(offset_s + start_s), text }));
            }
            Msg::Final { start_s, end_s, text } => match joiner.push(offset_s + start_s, offset_s + end_s, &text) {
                Some(Joined::New(line)) => {
                    shared.buffer.push(line.clone());
                    (shared.emit)(Emitted::Line(line));
                }
                Some(Joined::Extended { start_ms, end_ms, text }) => {
                    shared.buffer.extend(speaker, start_ms, end_ms, &text);
                    (shared.emit)(Emitted::Extended(LiveLineExtended { speaker: speaker.to_owned(), start_ms, end_ms, text }));
                }
                None => {}
            },
            Msg::Error(reason) => return Err(format!("Speechmatics: {reason}")),
            Msg::EndOfTranscript => return Ok(true),
            _ => {}
        }
        Ok(false)
    };

    loop {
        tokio::select! {
            _ = tick.tick() => {
                let stopping = shared.done();
                if frames > 0 && last_heard.elapsed() > SILENCE_LIMIT && !stopping {
                    return Err("Speechmatics stopped answering".to_owned());
                }
                // On Stop, the audio written since the last tick still goes out once.
                let samples = tail.read_new().map_err(|e| e.to_string())?;
                if !samples.is_empty() && !shared.failed.load(Ordering::SeqCst) {
                    let bytes: Vec<u8> = samples
                        .iter()
                        .flat_map(|s| ((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes())
                        .collect();
                    let sent = tokio::select! {
                        r = tokio::time::timeout(SEND_TIMEOUT, write.send(Message::binary(bytes))) => r,
                        () = ended(shared), if !stopping => break,
                    };
                    match sent {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => return Err(format!("Speechmatics: {e}")),
                        Err(_) => return Err("Speechmatics stopped answering".to_owned()),
                    }
                    frames += 1;
                    shared.streamed_ms.fetch_add((samples.len() as f64 / RATE * 1000.0) as u64, Ordering::SeqCst);
                }
                if stopping {
                    break;
                }
            }
            m = read.next() => match m {
                Some(Ok(Message::Text(t))) => {
                    last_heard = tokio::time::Instant::now();
                    handle(&t, &mut joiner)?;
                }
                Some(Ok(Message::Close(_))) | None => return Err("Speechmatics closed the connection".to_owned()),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("Speechmatics: {e}")),
            },
        }
    }
    if shared.failed.load(Ordering::SeqCst) {
        return Ok(());
    }
    // A clean end: tell Speechmatics, take the last finals, then close. Every step is bounded.
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, write.send(Message::text(end_message(frames)))).await;
    let drain = async {
        while let Some(Ok(m)) = read.next().await {
            if let Message::Text(t) = m {
                if matches!(handle(&t, &mut joiner), Ok(true) | Err(_)) {
                    break;
                }
            }
        }
    };
    let _ = tokio::time::timeout(END_WAIT, drain).await;
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, write.close()).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::time::Instant;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::Message;

    fn tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let d = std::env::temp_dir().join(format!("muninn-cloud-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An empty 16 kHz mono WAV that a background thread grows by 100 ms of tone every 20 ms.
    fn growing_wav(path: &Path, secs: usize) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        hound::WavWriter::create(path, spec).unwrap().finalize().unwrap();
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            for chunk in 0..secs * 10 {
                let bytes: Vec<u8> = (0..1_600)
                    .map(|i| (((chunk * 1_600 + i) as f32 * 0.07).sin() * 9_000.0) as i16)
                    .flat_map(i16::to_le_bytes)
                    .collect();
                std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&bytes).unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }

    #[derive(Clone, Copy)]
    enum Behaviour {
        Normal,
        CloseAfterStart,
        BadKey,
        Hang,
        /// Starts, then neither reads nor answers: a dead network that sent no FIN/RST.
        Silent,
    }

    #[derive(Debug, Default)]
    struct Seen {
        auth: Option<String>,
        binaries: u64,
        last_seq_no: Option<u64>,
        start: Option<String>,
    }

    /// A fake Speechmatics on 127.0.0.1. Reports what one connection did when it ends.
    fn fake_server(b: Behaviour) -> (String, mpsc::Receiver<Seen>) {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", std_listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std_listener.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
                loop {
                    let Ok((stream, _)) = listener.accept().await else { return };
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        if matches!(b, Behaviour::Hang) {
                            let _keep = stream;
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            return;
                        }
                        let mut seen = Seen::default();
                        let auth = Arc::new(Mutex::new(None));
                        let a = Arc::clone(&auth);
                        // The error type is fixed by tungstenite's accept callback.
                        #[allow(clippy::result_large_err)]
                        let cb = move |req: &Request, resp: Response| {
                            *a.lock().unwrap() = req.headers().get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned);
                            Ok(resp)
                        };
                        let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, cb).await else { return };
                        seen.auth = auth.lock().unwrap().clone();
                        if let Some(Ok(Message::Text(t))) = ws.next().await {
                            seen.start = Some(t.to_string());
                        }
                        match b {
                            Behaviour::BadKey => {
                                let _ = ws.send(Message::text(r#"{"message":"Error","type":"not_authorised","reason":"invalid key"}"#)).await;
                                let _ = ws.close(None).await;
                                let _ = tx.send(seen);
                                return;
                            }
                            Behaviour::Silent => {
                                let _ = ws.send(Message::text(r#"{"message":"RecognitionStarted"}"#)).await;
                                let _ = tx.send(seen);
                                tokio::time::sleep(Duration::from_secs(60)).await;
                                return;
                            }
                            Behaviour::CloseAfterStart => {
                                let _ = ws.send(Message::text(r#"{"message":"RecognitionStarted"}"#)).await;
                                tokio::time::sleep(Duration::from_millis(300)).await;
                                let _ = ws.close(None).await;
                                let _ = tx.send(seen);
                                return;
                            }
                            _ => {}
                        }
                        let _ = ws.send(Message::text(r#"{"message":"RecognitionStarted"}"#)).await;
                        while let Some(Ok(m)) = ws.next().await {
                            match m {
                                Message::Binary(_) => {
                                    seen.binaries += 1;
                                    let ack = format!(r#"{{"message":"AudioAdded","seq_no":{}}}"#, seen.binaries);
                                    let _ = ws.send(Message::text(ack)).await;
                                    if seen.binaries == 1 {
                                        let _ = ws.send(Message::text(r#"{"message":"AddPartialTranscript","metadata":{"transcript":"Dobar","start_time":0.1,"end_time":0.4}}"#)).await;
                                        let _ = ws.send(Message::text(r#"{"message":"AddTranscript","metadata":{"transcript":"Dobar dan.","start_time":0.1,"end_time":0.6}}"#)).await;
                                    }
                                }
                                Message::Text(t) => {
                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                                        if v["message"] == "EndOfStream" {
                                            seen.last_seq_no = v["last_seq_no"].as_u64();
                                            let _ = ws.send(Message::text(r#"{"message":"EndOfTranscript"}"#)).await;
                                            let _ = ws.close(None).await;
                                            break;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        let _ = tx.send(seen);
                    });
                }
            });
        });
        (url, rx)
    }

    struct Run {
        handle: CloudHandle,
        fails: mpsc::Receiver<String>,
        emitted: Arc<Mutex<Vec<Emitted>>>,
    }

    fn run(url: String, dir: &Path, key: Option<&str>) -> Run {
        let (ftx, fails) = mpsc::channel();
        let emitted = Arc::new(Mutex::new(Vec::new()));
        let e = Arc::clone(&emitted);
        let key = key.map(str::to_owned);
        let handle = spawn_cloud(CloudHooks {
            me: dir.join("x_me.wav"),
            them: dir.join("x_them.wav"),
            url,
            key: Box::new(move || Ok(key)),
            lang: Language::Sr,
            emit: Arc::new(move |ev| e.lock().unwrap().push(ev)),
            on_fail: Box::new(move |reason| {
                let _ = ftx.send(reason);
            }),
            buffer: None,
        });
        Run { handle, fails, emitted }
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let t = Instant::now();
        while !cond() {
            assert!(t.elapsed() < Duration::from_secs(8), "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_tls_backend_is_chosen_before_any_connection() {
        ensure_tls();
        ensure_tls(); // a second call is harmless
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    /// Touches the network: a real `wss://` handshake to Speechmatics with no key must not panic
    /// in rustls. `cargo test --lib tls_reaches_speechmatics -- --ignored`.
    #[test]
    #[ignore = "network"]
    fn tls_reaches_speechmatics() {
        ensure_tls();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // Reaching here at all means rustls did not panic. Speechmatics accepts the upgrade and
        // checks the key later (seen 2026-11-26), so either outcome is fine.
        match rt.block_on(tokio_tungstenite::connect_async(super::super::speechmatics::URL)) {
            Ok(_) => println!("TLS + WebSocket handshake OK"),
            Err(e) => println!("TLS OK, refused: {e}"),
        }
    }

    #[test]
    fn streams_audio_and_turns_finals_into_lines() {
        let dir = tmp("flow");
        growing_wav(&dir.join("x_me.wav"), 3);
        growing_wav(&dir.join("x_them.wav"), 3);
        let (url, seen) = fake_server(Behaviour::Normal);
        let r = run(url, &dir, Some("test-key"));
        let buf = r.handle.buffer();
        wait_for(|| buf.all().len() >= 2);
        std::thread::sleep(Duration::from_millis(300));
        r.handle.stop();
        let a = seen.recv_timeout(Duration::from_secs(3)).unwrap();
        let b = seen.recv_timeout(Duration::from_secs(3)).unwrap();
        for s in [&a, &b] {
            assert_eq!(s.auth.as_deref(), Some("Bearer test-key"));
            assert!(s.start.as_deref().unwrap_or_default().contains(r#""language":"hr""#));
            assert!(s.binaries > 0);
            assert_eq!(s.last_seq_no, Some(s.binaries), "EndOfStream names the last frame sent");
        }
        let lines = buf.all();
        assert!(lines.iter().any(|l| l.speaker == "Ja" && l.text == "Dobar dan."));
        assert!(lines.iter().any(|l| l.speaker == "Oni" && l.text == "Dobar dan."));
        assert!(r.emitted.lock().unwrap().iter().any(|e| matches!(e, Emitted::Partial(p) if p.text == "Dobar")));
        assert!(r.fails.try_recv().is_err(), "a clean stop is not a failure");
    }

    #[test]
    fn a_dropped_connection_fails_over_once() {
        let dir = tmp("drop");
        growing_wav(&dir.join("x_me.wav"), 3);
        growing_wav(&dir.join("x_them.wav"), 3);
        let (url, _seen) = fake_server(Behaviour::CloseAfterStart);
        let r = run(url, &dir, Some("test-key"));
        let reason = r.fails.recv_timeout(Duration::from_secs(5)).expect("one failure");
        assert!(!reason.is_empty());
        r.handle.stop();
        assert!(r.fails.try_recv().is_err(), "reported once, not per track");
    }

    #[test]
    fn a_bad_key_fails_without_leaking_it() {
        let dir = tmp("badkey");
        growing_wav(&dir.join("x_me.wav"), 2);
        growing_wav(&dir.join("x_them.wav"), 2);
        let (url, _seen) = fake_server(Behaviour::BadKey);
        let r = run(url, &dir, Some("test-key"));
        let reason = r.fails.recv_timeout(Duration::from_secs(5)).expect("a failure");
        assert!(reason.contains("not_authorised"), "{reason}");
        assert!(!reason.contains("test-key"), "{reason}");
        r.handle.stop();
    }

    #[test]
    fn stop_is_quick_when_the_handshake_hangs() {
        let dir = tmp("hang");
        growing_wav(&dir.join("x_me.wav"), 2);
        growing_wav(&dir.join("x_them.wav"), 2);
        let (url, _seen) = fake_server(Behaviour::Hang);
        let r = run(url, &dir, Some("test-key"));
        std::thread::sleep(Duration::from_millis(300));
        let t = Instant::now();
        r.handle.stop();
        assert!(t.elapsed() < Duration::from_millis(2_500), "stop took {:?}", t.elapsed());
    }

    #[test]
    fn a_silent_server_fails_over_and_stop_stays_quick() {
        let dir = tmp("silent");
        growing_wav(&dir.join("x_me.wav"), 12);
        growing_wav(&dir.join("x_them.wav"), 12);
        let (url, _seen) = fake_server(Behaviour::Silent);
        let r = run(url, &dir, Some("test-key"));
        let t = Instant::now();
        let reason = r.fails.recv_timeout(Duration::from_secs(9)).expect("a stall is a failure");
        assert!(reason.contains("stopped answering"), "{reason}");
        assert!(t.elapsed() < Duration::from_secs(8), "noticed after {:?}", t.elapsed());
        let t = Instant::now();
        r.handle.stop();
        assert!(t.elapsed() < Duration::from_millis(2_500), "stop took {:?}", t.elapsed());
    }

    #[test]
    fn stop_is_quick_while_the_server_is_silent() {
        let dir = tmp("silent-stop");
        growing_wav(&dir.join("x_me.wav"), 12);
        growing_wav(&dir.join("x_them.wav"), 12);
        let (url, _seen) = fake_server(Behaviour::Silent);
        let r = run(url, &dir, Some("test-key"));
        std::thread::sleep(Duration::from_secs(2));
        let t = Instant::now();
        r.handle.stop();
        assert!(t.elapsed() < Duration::from_millis(2_500), "stop took {:?}", t.elapsed());
    }

    #[test]
    fn no_key_fails_without_connecting() {
        let dir = tmp("nokey");
        let (url, seen) = fake_server(Behaviour::Normal);
        let r = run(url, &dir, None);
        let reason = r.fails.recv_timeout(Duration::from_secs(3)).expect("a failure");
        assert!(reason.contains("Settings"), "{reason}");
        r.handle.stop();
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err(), "never connected");
    }
}
