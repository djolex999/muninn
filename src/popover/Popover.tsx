import { useEffect, useState } from "react";
import { commands, type PingReply, type ProbeReport, type ProbeTrack } from "../bindings";
import "./popover.css";

function describe(label: string, t: ProbeTrack): string {
  if (t.error) return `${label}: ERROR ${t.error}`;
  if (t.frames === 0) return `${label}: ${t.device ?? "?"} · NO CALLBACKS (output device idle, or permission pending/denied)`;
  const peak = t.peak ?? 0; // f32 is typed number | null (NaN serializes as null)
  const db = peak > 0 ? `${(20 * Math.log10(peak)).toFixed(1)} dBFS` : "ZERO (denied or silent)";
  return `${label}: ${t.device ?? "?"} · ${t.frames} samples · peak ${db} · ${t.xruns} xruns`;
}

export function Popover() {
  const [reply, setReply] = useState<PingReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<ProbeReport | string | "running" | null>(null);

  useEffect(() => {
    commands.ping("popover").then(setReply, (e: unknown) => setError(JSON.stringify(e)));
  }, []);

  // TODO(M1): temporary M0 permission smoke test; replaced by the real recorder.
  const runProbe = (chime: boolean) => {
    setProbe("running");
    commands.permissionProbe(chime).then(setProbe, (e: unknown) => setProbe(JSON.stringify(e)));
  };

  return (
    <div className="popover">
      <header className="popover__head">
        <span className="popover__logo" aria-hidden="true" />
        <span className="popover__name">Muninn</span>
      </header>
      <p className="popover__reply">
        {error ?? (reply ? `${reply.message} (v${reply.app_version})` : "Calling Rust…")}
      </p>
      <button className="popover__probe" onClick={() => runProbe(true)} disabled={probe === "running"}>
        Test mic + system audio, with chime (M0)
      </button>
      <button className="popover__probe" onClick={() => runProbe(false)} disabled={probe === "running"}>
        Test idle tap, no sound (M0)
      </button>
      {probe === "running" && <p className="popover__reply">Listening up to 8 s… (with-chime plays a sound; idle test: keep everything silent)</p>}
      {probe !== null && probe !== "running" && (
        <pre className="popover__report">
          {typeof probe === "string"
            ? probe
            : `${describe("Mic", probe.mic)}\n${describe("System", probe.system)}`}
        </pre>
      )}
    </div>
  );
}
