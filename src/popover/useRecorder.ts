import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type AppError,
  type Levels,
  type RecordingResult,
  type SessionKind,
} from "../bindings";

export type Phase = "idle" | "starting" | "recording" | "stopping" | "done";

const EMPTY_LEVELS: Levels = {
  elapsed_ms: 0,
  me_peak: 0,
  them_peak: 0,
  me_idle_ms: 0,
  them_idle_ms: 0,
};

export function describeError(e: unknown): string {
  const err = e as Partial<AppError> | null;
  switch (err?.kind) {
    case "Capture":
    case "Download":
    case "Calendar":
    case "Transcribe":
    case "Summarize":
    case "Note":
    case "Io":
    case "Keychain":
    case "Internal":
      return err.message ?? err.kind;
    case "TranscribeCancelled":
      return "Transcription cancelled";
    case "DownloadInProgress":
      return "A download is already running";
    case "DownloadCancelled":
      return "Download cancelled";
    case "Settings":
      return err.message ?? err.kind;
    case "Busy":
      return "A start or stop is already in progress";
    case "AlreadyRecording":
      return "Already recording";
    case "NotRecording":
      return "Not recording";
    default:
      return JSON.stringify(e);
  }
}

/** The recording itself lives in Rust; this hook mirrors it for the popover. */
export function useRecorder() {
  const [phase, setPhase] = useState<Phase>("idle");
  const [title, setTitle] = useState("");
  /** What the running (or just started) recording is for; null when idle. */
  const [kind, setKind] = useState<SessionKind | null>(null);
  const [micDevice, setMicDevice] = useState("Microphone");
  const [levels, setLevels] = useState<Levels>(EMPTY_LEVELS);
  const [result, setResult] = useState<RecordingResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const phaseRef = useRef(phase);
  phaseRef.current = phase;

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void events.levels.listen((e) => setLevels(e.payload)).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    // The global shortcut can start or stop a recording without the popover: follow it. Our own
    // Start and Stop set the phase themselves, so only the idle and recording phases react.
    let unlistenChanged: (() => void) | undefined;
    void events.recordingChanged
      .listen((e) => {
        const { active, kind: k, title: t, mic_device } = e.payload;
        if (active && (phaseRef.current === "idle" || phaseRef.current === "done")) {
          setError(null);
          setResult(null);
          setLevels(EMPTY_LEVELS);
          setTitle(t ?? "");
          setKind(k);
          if (mic_device) setMicDevice(mic_device);
          setPhase("recording");
        } else if (!active && phaseRef.current === "recording") {
          setPhase("idle");
        }
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenChanged = fn;
      });
    // The popover webview can be re-created while a recording runs: resync from Rust.
    void commands.recordingStatus().then((s) => {
      if (s.active) {
        setPhase("recording");
        setTitle(s.title ?? "");
        setKind(s.kind);
        if (s.mic_device) setMicDevice(s.mic_device);
      }
    });
    return () => {
      cancelled = true;
      unlisten?.();
      unlistenChanged?.();
    };
  }, []);

  /** Runs a start command and follows it into the recording phase. */
  const begin = useCallback(
    async (k: SessionKind, run: () => Promise<{ mic_device: string; warning: string | null }>) => {
      setError(null);
      setWarning(null);
      setResult(null);
      setLevels(EMPTY_LEVELS);
      setKind(k);
      setPhase("starting");
      try {
        const info = await run();
        setMicDevice(info.mic_device);
        setWarning(info.warning);
        setPhase("recording");
      } catch (e) {
        setError(describeError(e));
        setKind(null);
        setPhase("idle");
      }
    },
    [],
  );

  const start = useCallback(
    () => begin("Meeting", () => commands.startRecording(title.trim() || "Meeting")),
    [begin, title],
  );
  const startIdea = useCallback(() => begin("Idea", () => commands.startIdea()), [begin]);
  const startInPerson = useCallback(
    () => begin("InPerson", () => commands.startInPerson(title.trim() || "Razgovor")),
    [begin, title],
  );
  const startVoiceComment = useCallback(
    (notePath: string) => begin("Clip", () => commands.startVoiceComment(notePath)),
    [begin],
  );

  const stop = useCallback(async () => {
    setPhase("stopping");
    try {
      const stopped = await commands.stopRecording();
      setResult(stopped);
      // Kept, but a track failed or the note was not queued: the text says where the audio is.
      setError(stopped.problem ?? null);
      setPhase("done");
    } catch (e) {
      setError(describeError(e));
      setPhase("idle");
    }
  }, []);

  const discard = useCallback(async () => {
    setPhase("stopping");
    try {
      await commands.discardRecording();
    } catch (e) {
      setError(describeError(e));
    }
    setPhase("idle");
  }, []);

  const reset = useCallback(() => {
    setResult(null);
    setPhase("idle");
  }, []);

  return {
    phase,
    kind,
    title,
    setTitle,
    micDevice,
    levels,
    result,
    error,
    warning,
    start,
    startIdea,
    startInPerson,
    startVoiceComment,
    stop,
    discard,
    reset,
  };
}
