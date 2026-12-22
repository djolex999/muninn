import { useRef } from "react";

const BARS = 20;
const FLOOR_DB = -60;
/** No callback for this long means the track is idle or has no permission (lesson L1). */
const IDLE_MS = 2500;

function level(peak: number | null): number {
  const p = peak ?? 0;
  if (p <= 0) return 0;
  const db = 20 * Math.log10(p);
  return Math.min(1, Math.max(0, (db - FLOOR_DB) / -FLOOR_DB));
}

/** A voice peaks above this; room noise and a ducked mic do not. */
const VOICE_PEAK = 0.02;
/** shortcut: a listener who says nothing this long gets the hint too, harmless; tune if noisy. */
const QUIET_WARN_MS = 30_000;

type Props = {
  label: string;
  device: string;
  peak: number | null;
  idleMs: number;
  /** Pass the recording clock for a microphone meter to warn when it has been silent for a while. */
  elapsedMs?: number;
};

export function Meter({ label, device, peak, idleMs, elapsedMs }: Props) {
  // Starts at the clock, not 0: the meter mounts again mid-call after a cancelled Discard.
  const lastVoiceMs = useRef(elapsedMs ?? 0);
  if (elapsedMs !== undefined) {
    if (elapsedMs < lastVoiceMs.current || (peak ?? 0) > VOICE_PEAK) lastVoiceMs.current = elapsedMs;
  }
  const quiet = elapsedMs !== undefined && elapsedMs - lastVoiceMs.current > QUIET_WARN_MS;
  const idle = idleMs > IDLE_MS;
  const lit = idle ? 0 : Math.round(level(peak) * BARS);
  return (
    <div className="meter">
      <div className="meter__head">
        <span className="meter__label">{label}</span>
        <span className={idle || quiet ? "meter__device meter__device--warn" : "meter__device"}>
          {idle ? "No signal" : quiet ? "No voice for 30 s: check the mic" : device}
        </span>
      </div>
      <div className="meter__bars" aria-hidden="true">
        {Array.from({ length: BARS }, (_, i) => (
          <span key={i} className={i < lit ? "meter__bar meter__bar--on" : "meter__bar"} />
        ))}
      </div>
    </div>
  );
}
