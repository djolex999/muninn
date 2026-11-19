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

type Props = { label: string; device: string; peak: number | null; idleMs: number };

export function Meter({ label, device, peak, idleMs }: Props) {
  const idle = idleMs > IDLE_MS;
  const lit = idle ? 0 : Math.round(level(peak) * BARS);
  return (
    <div className="meter">
      <div className="meter__head">
        <span className="meter__label">{label}</span>
        <span className={idle ? "meter__device meter__device--warn" : "meter__device"}>
          {idle ? "No signal" : device}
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
