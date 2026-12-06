import { useCallback, useEffect, useState } from "react";
import { commands, events, type ConsentState, type Levels } from "../bindings";
import { Meter } from "./Meter";
import { macOr } from "../shared/platform";
import { describeError } from "./useRecorder";

/** "Check now" is offered from here (the same number as `CHECK_NOW_FROM_MS` in Rust). */
const CHECK_NOW_FROM_MS = 8000;

type InPerson = {
  consent: ConsentState;
  /** The refusal to show after Rust discarded a recording, until the user closes it. */
  refusal: ConsentState | null;
  dismissRefusal: () => void;
  /** The sentence to say; it comes from Rust, the UI holds no copy. */
  sentence: string;
  mailAfter: boolean;
  /** Resolves to an error text when the switch could not be set (and was put back), else null. */
  setMailAfter: (on: boolean) => Promise<string | null>;
  checkNow: () => Promise<string | null>;
};

/** The consent state of the in-person recording. Rust owns it; this mirrors it. */
export function useInPerson(): InPerson {
  const [consent, setConsent] = useState<ConsentState>({ state: "Listening" });
  const [dismissed, setDismissed] = useState(false);
  const [sentence, setSentence] = useState("");
  const [mailAfter, setMail] = useState(false);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void events.consentChanged
      .listen((e) => {
        setDismissed(false);
        setConsent(e.payload.state);
        // A new recording starts with the switch off (Rust resets it with the consent state).
        if (e.payload.state.state === "Listening") setMail(false);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    // The popover can be re-created while a recording runs: resync. A refusal from an earlier
    // recording is not shown again (it was announced when it happened).
    void commands.inPersonStatus().then((s) => {
      if (cancelled) return;
      setSentence(s.sentence);
      if (!isRefusal(s.consent)) setConsent(s.consent);
      setMail(s.mail_after);
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // Rolls the switch back when Rust refused, and returns the reason for the screen to show.
  const setMailAfter = useCallback(async (on: boolean) => {
    setMail(on);
    try {
      await commands.setMailAfter(on);
      return null;
    } catch (e) {
      setMail(!on);
      return describeError(e);
    }
  }, []);

  const checkNow = useCallback(async () => {
    try {
      await commands.consentCheckNow();
      return null;
    } catch (e) {
      return describeError(e);
    }
  }, []);

  const refusal = isRefusal(consent) && !dismissed ? consent : null;
  return {
    consent,
    refusal,
    dismissRefusal: () => setDismissed(true),
    sentence,
    mailAfter,
    setMailAfter,
    checkNow,
  };
}

/**
 * "Ask and record" from the Snimam? prompt hands over the calendar event's title. Rust keeps it
 * until the popover takes it (on open, or when `InPersonRequested` arrives while it is open).
 */
export function usePendingInPerson(setTitle: (title: string) => void) {
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    const take = () =>
      void commands.takePendingInPerson().then((title) => {
        if (!cancelled && title) setTitle(title);
      });
    take();
    void events.inPersonRequested
      .listen((e) => {
        setTitle(e.payload.title);
        // The pending value is consumed here too, so a later open does not prefill it again.
        void commands.takePendingInPerson();
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [setTitle]);
}

/** The states in which Rust threw the recording away. */
export function isRefusal(c: ConsentState): boolean {
  return (
    c.state === "Refused" || c.state === "Unclear" || c.state === "ModelMissing" || c.state === "Failed"
  );
}

function ConsentCard({ consent, elapsedMs, onCheckNow }: {
  consent: ConsentState;
  elapsedMs: number;
  onCheckNow: () => void;
}) {
  switch (consent.state) {
    case "Heard":
      return (
        <div className="consent consent--ok">
          <span className="consent__title">Consent heard at {consent.at}</span>
          {consent.quote !== "" && <span className="consent__quote">“{consent.quote}”</span>}
          <span className="consent__sub">Clip kept with the note.</span>
        </div>
      );
    case "Checking":
      return (
        <div className="consent">
          <span className="consent__title">Checking the answer…</span>
          <span className="consent__sub">The recording keeps running.</span>
        </div>
      );
    default:
      return (
        <div className="consent">
          <span className="consent__title">Listening for a yes</span>
          <span className="consent__sub">
            Ask the question out loud. Without a yes in the first 20 seconds the recording is discarded.
          </span>
          {elapsedMs >= CHECK_NOW_FROM_MS && (
            <button className="btn btn--ghost consent__check" onClick={onCheckNow}>
              Check now
            </button>
          )}
        </div>
      );
  }
}

type ScreenProps = {
  levels: Levels;
  micDevice: string;
  clock: string;
  stopping: boolean;
  inPerson: InPerson;
  onStop: () => void;
  onDiscard: () => void;
};

/** In-person mode: the mic only, consent first. Whisper runs after Stop (and once for consent). */
export function InPersonScreen({ levels, micDevice, clock, stopping, inPerson, onStop, onDiscard }: ScreenProps) {
  const [checkError, setCheckError] = useState<string | null>(null);
  const [mailError, setMailError] = useState<string | null>(null);
  const onCheckNow = () => {
    setCheckError(null);
    void inPerson.checkNow().then(setCheckError);
  };
  const onMailToggle = (on: boolean) => {
    setMailError(null);
    void inPerson.setMailAfter(on).then(setMailError);
  };
  return (
    <>
      <div className="popover__clock">
        <span className="popover__time">{clock}</span>
      </div>
      <div className="popover__meters">
        <Meter label="Room" device={micDevice} peak={levels.me_peak} idleMs={levels.me_idle_ms} />
      </div>
      <div className="consent__ask">
        <span className="field__label">1 · Ask first</span>
        <p className="consent__sentence">“{inPerson.sentence}”</p>
      </div>
      <ConsentCard consent={inPerson.consent} elapsedMs={levels.elapsed_ms} onCheckNow={onCheckNow} />
      {checkError && <p className="popover__error">{checkError}</p>}
      <p className="popover__hint">Keep the lid open, the {macOr("Mac", "laptop")} mic turns off when it closes.</p>
      <div className="popover__actions">
        <label className="consent__mail">
          <span>Send summary to attendees after</span>
          <input
            className="watch__switch"
            type="checkbox"
            role="switch"
            aria-label="Send summary to attendees after"
            checked={inPerson.mailAfter}
            onChange={(e) => onMailToggle(e.target.checked)}
          />
        </label>
        {mailError && <p className="popover__error">{mailError}</p>}
        <button className="btn btn--stop" onClick={onStop} disabled={stopping}>
          <span className="btn__square" aria-hidden="true" />
          {stopping ? "Saving…" : "Stop and make notes"}
        </button>
        <button className="btn btn--ghost btn--danger" onClick={onDiscard} disabled={stopping}>
          Discard
        </button>
        <p className="popover__hint">A mail draft only opens in your mail app. Nothing is sent.</p>
      </div>
    </>
  );
}

function refusalText(c: ConsentState): string {
  switch (c.state) {
    case "ModelMissing":
      return "Consent cannot be checked until the model is downloaded. Recording discarded.";
    case "Failed":
      return `Consent could not be checked (${c.message}). Recording discarded.`;
    default:
      return "No consent heard. Recording discarded.";
  }
}

/** Shown after Rust discarded an in-person recording. */
export function ConsentRefused({ consent, starting, onStartAgain, onClose }: {
  consent: ConsentState;
  starting: boolean;
  onStartAgain: () => void;
  onClose: () => void;
}) {
  return (
    <div className="popover__form">
      <div className="consent consent--no">
        <span className="consent__title">{refusalText(consent)}</span>
        <span className="consent__sub">Nothing was kept.</span>
      </div>
      <button className="btn btn--record" onClick={onStartAgain} disabled={starting}>
        <span className="btn__dot" aria-hidden="true" />
        {starting ? "Starting…" : "Start again"}
      </button>
      <button className="btn btn--ghost" onClick={onClose}>
        Close
      </button>
    </div>
  );
}
