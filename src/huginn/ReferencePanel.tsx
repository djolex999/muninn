import { useEffect, useState } from "react";
import { commands } from "../bindings";
import { describeError } from "../popover/useRecorder";

/** Rust's cap (HUGINN_REFERENCE_MAX_CHARS). */
const MAX_CHARS = 20_000;

/**
 * Text pasted for Huginn (CV, job description, prepared answers). Saved on blur. Huginn reads it
 * in interview calls (M30), and in other calls only if it was edited during that call.
 */
export function ReferencePanel() {
  const [text, setText] = useState("");
  const [saved, setSaved] = useState("");
  const [status, setStatus] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void commands.getSettings().then(
      (s) => {
        if (cancelled) return;
        setText(s.huginn_reference);
        setSaved(s.huginn_reference);
      },
      (e: unknown) => setStatus(describeError(e)),
    );
    return () => {
      cancelled = true;
    };
  }, []);

  const save = async () => {
    if (text === saved) return;
    try {
      const kept = await commands.setHuginnReference(text);
      setSaved(kept);
      setText(kept);
      setStatus(kept.length < text.length ? `Saved, cut to ${MAX_CHARS.toLocaleString()} characters` : "Saved");
    } catch (e: unknown) {
      setStatus(describeError(e));
    }
  };

  return (
    <div className="hg-reference">
      <textarea
        className="hg-reference__input"
        aria-label="Reference for Huginn"
        placeholder="Paste your CV, the job description or prepared answers. Huginn uses this to suggest answers."
        value={text}
        maxLength={MAX_CHARS}
        onChange={(e) => {
          setText(e.target.value);
          setStatus(null);
        }}
        onBlur={() => void save()}
      />
      <p className="hg-reference__status">
        {status ?? (text === saved ? `${text.length.toLocaleString()} characters · used in interview calls, or when edited during a call` : "Saves when you click away")}
      </p>
    </div>
  );
}
