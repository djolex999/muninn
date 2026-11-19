import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type AppError, type Levels, type RecordingResult } from "../bindings";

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
    case "Transcribe":
    case "Summarize":
    case "Note":
    case "Io":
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
        const { active, title: t, mic_device } = e.payload;
        if (active && (phaseRef.current === "idle" || phaseRef.current === "done")) {
          setError(null);
          setResult(null);
          setLevels(EMPTY_LEVELS);
          setTitle(t ?? "");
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
        if (s.mic_device) setMicDevice(s.mic_device);
      }
    });
    return () => {
      cancelled = true;
      unlisten?.();
      unlistenChanged?.();
    };
  }, []);

  const start = useCallback(async () => {
    setError(null);
    setWarning(null);
    setResult(null);
    setLevels(EMPTY_LEVELS);
    setPhase("starting");
    try {
      const info = await commands.startRecording(title.trim() || "Meeting");
      setMicDevice(info.mic_device);
      setWarning(info.warning);
      setPhase("recording");
    } catch (e) {
      setError(describeError(e));
      setPhase("idle");
    }
  }, [title]);

  const stop = useCallback(async () => {
    setPhase("stopping");
    try {
      setResult(await commands.stopRecording());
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

  return { phase, title, setTitle, micDevice, levels, result, error, warning, start, stop, discard, reset };
}
