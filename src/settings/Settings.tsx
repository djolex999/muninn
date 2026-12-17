import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  commands,
  events,
  type CalAuth,
  type Language,
  type Settings_Serialize,
  type Summarizer,
  type VirSend,
} from "../bindings";
import { useEvent } from "../notepad/hooks";
import { describeError } from "../popover/useRecorder";
import { IS_WINDOWS, macOr, THIS_COMPUTER, usePlatform } from "../shared/platform";
import { useNotes } from "../shared/useNotes";
import { useTheme, type Theme } from "../shared/theme";
import { SETTINGS_KEY, useSettings } from "../shared/useSettings";
import { captureShortcut, shortcutGlyphs } from "./shortcut";
import "./settings.css";

type Errors = Record<string, string>;

const THEME_OPTIONS: readonly { value: Theme; text: string }[] = [
  { value: "system", text: "System" },
  { value: "light", text: "Light" },
  { value: "dark", text: "Dark" },
];
type Commit = (field: string, patch: Partial<Settings_Serialize>) => Promise<boolean>;

const DEBOUNCE_MS = 400;

// ---------- small building blocks ----------

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="st-section">
      <h2 className="st-section__title">{title}</h2>
      {children}
    </section>
  );
}

function Row(props: { label: string; hint?: ReactNode; error?: string | undefined; children?: ReactNode }) {
  return (
    <div className="st-row">
      <div className="st-row__text">
        <span className="st-row__label">{props.label}</span>
        {props.hint !== undefined && <span className="st-row__hint">{props.hint}</span>}
        {props.error !== undefined && <span className="st-row__error">{props.error}</span>}
      </div>
      <div className="st-row__control">{props.children}</div>
    </div>
  );
}

const STORE_NAME = macOr("Keychain", "Windows Credential Manager");
const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** A warning (not an error) when Ollama is not on this Mac: transcripts would leave it. */
function ollamaRemoteWarning(url: string): string | undefined {
  try {
    const { hostname } = new URL(url);
    return LOOPBACK_HOSTS.has(hostname)
      ? undefined
      : `${hostname} is not ${THIS_COMPUTER}: your transcripts will be sent there.`;
  } catch {
    return undefined; // the backend rejects a URL that does not parse and the error shows below
  }
}

function Segmented<T extends string>(props: {
  label: string;
  value: T;
  options: readonly { value: T; text: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div className="st-seg" role="group" aria-label={props.label}>
      {props.options.map((o) => (
        <button
          key={o.value}
          className={o.value === props.value ? "st-seg__btn st-seg__btn--on" : "st-seg__btn"}
          aria-pressed={o.value === props.value}
          onClick={() => props.onChange(o.value)}
        >
          {o.text}
        </button>
      ))}
    </div>
  );
}

/** A text field that saves about 400 ms after typing stops, and on blur. */
function DebouncedText(props: {
  value: string;
  label: string;
  mono?: boolean;
  width?: number;
  onCommit: (text: string) => Promise<boolean>;
}) {
  // null: not being edited, show the saved value. The saved value stays the source of truth.
  const [draft, setDraft] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const pending = useRef<string | null>(null);
  // The parent passes a new function every render; a ref keeps `flush` (and the unmount effect
  // below) stable so a re-render never saves early.
  const commitRef = useRef(props.onCommit);
  commitRef.current = props.onCommit;

  const flush = useCallback(() => {
    window.clearTimeout(timer.current);
    const text = pending.current;
    pending.current = null;
    if (text === null) return;
    void commitRef.current(text).then((ok) => {
      if (ok) setDraft((d) => (d === text ? null : d));
    });
  }, []);

  // A change still waiting when the window closes is saved, not dropped.
  useEffect(() => flush, [flush]);

  return (
    <input
      className={props.mono ? "st-input st-input--mono" : "st-input"}
      style={props.width ? { width: props.width } : undefined}
      type="text"
      aria-label={props.label}
      value={draft ?? props.value}
      spellCheck={false}
      onChange={(e) => {
        const text = e.target.value;
        setDraft(text);
        pending.current = text;
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(flush, DEBOUNCE_MS);
      }}
      onBlur={flush}
    />
  );
}

function Switch(props: { label: string; checked: boolean; disabled?: boolean; onChange: (v: boolean) => void }) {
  return (
    <input
      className="st-switch"
      type="checkbox"
      role="switch"
      aria-label={props.label}
      checked={props.checked}
      disabled={props.disabled === true}
      onChange={(e) => props.onChange(e.target.checked)}
    />
  );
}

// ---------- Claude API key ----------

interface KeyRowProps {
  label: string;
  /** Shown while the key is stored; never the key itself. */
  mask: string;
  placeholder: string;
  notSetHint: string;
  queryKey: string;
  has: () => Promise<boolean>;
  save: (key: string) => Promise<null>;
  clear: () => Promise<null>;
}

/** A secret kept in the Keychain: add, replace or remove; never read back. */
function KeyRow({ label, mask, placeholder, notSetHint, queryKey, has: hasKey, save, clear }: KeyRowProps) {
  const client = useQueryClient();
  const has = useQuery({
    queryKey: [queryKey],
    queryFn: () => hasKey(),
    staleTime: 0,
  });
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | undefined>(undefined);

  const refresh = () => client.invalidateQueries({ queryKey: [queryKey] });

  const onSave = async () => {
    const key = value;
    // The key leaves React state right away; only this call's local copy remains.
    setValue("");
    setEditing(false);
    setError(undefined);
    try {
      await save(key);
    } catch (e) {
      setError(describeError(e));
    }
    await refresh();
  };

  const onRemove = async () => {
    setError(undefined);
    try {
      await clear();
    } catch (e) {
      setError(describeError(e));
    }
    await refresh();
  };

  const stored = has.data === true;
  const checkError = has.isError ? describeError(has.error) : undefined;

  return (
    <Row
      label={label}
      hint={stored ? `Stored in ${STORE_NAME}` : notSetHint}
      error={error ?? checkError}
    >
      {editing ? (
        <div className="st-inline">
          <input
            className="st-input st-input--mono"
            type="password"
            autoComplete="off"
            aria-label={label}
            placeholder={placeholder}
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && value.trim() !== "") void onSave();
              if (e.key === "Escape") {
                setValue("");
                setEditing(false);
              }
            }}
          />
          <button className="st-btn" onClick={() => void onSave()} disabled={value.trim() === ""}>
            Save
          </button>
          <button
            className="st-link"
            onClick={() => {
              setValue("");
              setEditing(false);
            }}
          >
            Cancel
          </button>
        </div>
      ) : (
        <div className="st-inline">
          {stored && <span className="st-mask">{mask}</span>}
          <button className="st-btn" onClick={() => setEditing(true)}>
            {stored ? "Replace" : "Add key"}
          </button>
          {stored && (
            <button className="st-link st-link--danger" onClick={() => void onRemove()}>
              Remove
            </button>
          )}
        </div>
      )}
    </Row>
  );
}

// ---------- remembered voices (M26) ----------

const REMEMBERED_VOICES_KEY = ["remembered-voices"];

function RememberedVoiceRow({ name, calls }: { name: string; calls: number }) {
  const client = useQueryClient();
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const onForget = async () => {
    setError(undefined);
    try {
      await commands.forgetVoice(name);
    } catch (e) {
      setError(describeError(e));
    }
    setConfirming(false);
    await client.invalidateQueries({ queryKey: REMEMBERED_VOICES_KEY });
  };
  return (
    <Row label={name} hint={calls === 1 ? "1 call" : `${calls} calls`} error={error}>
      {confirming ? (
        <div className="st-inline">
          <span className="st-row__hint">Forget {name}&apos;s voice?</span>
          <button className="st-btn st-btn--danger" onClick={() => void onForget()}>
            Forget
          </button>
          <button className="st-link" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      ) : (
        <button className="st-link st-link--danger" onClick={() => setConfirming(true)}>
          Forget
        </button>
      )}
    </Row>
  );
}

function RememberedVoices() {
  const voices = useQuery({
    queryKey: REMEMBERED_VOICES_KEY,
    queryFn: () => commands.rememberedVoices(),
    staleTime: 0,
  });
  return (
    <>
      <p className="st-voices__note">
        Voice fingerprints stay on this Mac and are only used to put names on the other voices in your notes.
      </p>
      {voices.isError && <p className="st-row__error">{describeError(voices.error)}</p>}
      {voices.data?.length === 0 && (
        <p className="st-row__hint">None yet. Name a voice in a note and keep “Remember this voice” checked.</p>
      )}
      {voices.data?.map((v) => <RememberedVoiceRow key={v.name} name={v.name} calls={v.calls} />)}
    </>
  );
}

function ClaudeKeyRow() {
  return (
    <KeyRow
      label="Claude API key"
      mask="sk-ant-••••••••"
      placeholder="sk-ant-…"
      notSetHint={`Not set. Stored in ${STORE_NAME} once you save it.`}
      queryKey="has-claude-key"
      has={commands.hasClaudeKey}
      save={commands.setClaudeKey}
      clear={commands.clearClaudeKey}
    />
  );
}

function SpeechmaticsKeyRow() {
  return (
    <KeyRow
      label="Speechmatics key"
      mask="••••••••"
      placeholder="Speechmatics API key"
      notSetHint={`For the cloud live transcript. Saved in ${STORE_NAME}, never shown again.`}
      queryKey="has-speechmatics-key"
      has={commands.hasSpeechmaticsKey}
      save={commands.setSpeechmaticsKey}
      clear={commands.clearSpeechmaticsKey}
    />
  );
}

// ---------- shortcut ----------

function ShortcutField(props: {
  label: string;
  hint?: ReactNode;
  shortcut: string;
  error?: string | undefined;
  onCommit: (s: string) => Promise<boolean>;
}) {
  const [capturing, setCapturing] = useState(false);
  const { onCommit } = props;
  return (
    <Row label={props.label} hint={props.hint} error={props.error}>
      <button
        className={capturing ? "st-btn st-btn--key st-btn--capturing" : "st-btn st-btn--key"}
        aria-label={`Change shortcut, currently ${shortcutGlyphs(props.shortcut)}`}
        onClick={() => setCapturing(true)}
        onBlur={() => setCapturing(false)}
        onKeyDown={(e) => {
          if (!capturing) return;
          e.preventDefault();
          e.stopPropagation();
          const result = captureShortcut(e);
          if (result.kind === "cancel") setCapturing(false);
          else if (result.kind === "shortcut") {
            setCapturing(false);
            // The shown shortcut is always the saved one: a failed registration keeps the old.
            void onCommit(result.value);
          }
        }}
      >
        {capturing ? "Press keys… (Esc cancels)" : shortcutGlyphs(props.shortcut)}
      </button>
    </Row>
  );
}

// ---------- microphone ----------

function MicrophoneRow(props: { current: string | null; error?: string | undefined; onChange: (name: string | null) => void }) {
  const devices = useQuery({
    queryKey: ["input-devices"],
    queryFn: () => commands.listInputDevices(),
    // Re-read when the window gains focus (a headset may have been plugged in).
    staleTime: 0,
  });
  const names = (devices.data ?? []).map((d) => d.name);
  const missing = props.current !== null && !names.includes(props.current);
  return (
    <Row
      label="Microphone"
      error={props.error ?? (devices.isError ? describeError(devices.error) : undefined)}
    >
      <select
        className="st-select"
        aria-label="Microphone"
        value={props.current ?? ""}
        onChange={(e) => props.onChange(e.target.value === "" ? null : e.target.value)}
      >
        <option value="">System default</option>
        {missing && props.current !== null && (
          <option value={props.current}>{props.current} (not connected)</option>
        )}
        {(devices.data ?? []).map((d) => (
          <option key={d.name} value={d.name}>
            {d.name}
            {d.is_default ? " (default)" : ""}
          </option>
        ))}
      </select>
    </Row>
  );
}

// ---------- calendar ----------

const CALENDAR_TEXT: Record<CalAuth, string> = {
  NotDetermined: "Calendar not connected",
  Authorized: "Calendar connected",
  Denied: "Calendar access denied: allow it in System Settings > Privacy & Security > Calendars",
};

function ScreenshotRow() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: ["screen-capture-allowed"],
    queryFn: () => commands.screenCaptureAllowed(),
    // Re-read when the window gains focus: the user may have changed it in System Settings.
    staleTime: 0,
  });
  const [error, setError] = useState<string | undefined>(undefined);

  const request = async () => {
    setError(undefined);
    try {
      await commands.requestScreenCapture();
    } catch (e) {
      setError(describeError(e));
    }
    await client.invalidateQueries({ queryKey: ["screen-capture-allowed"] });
  };

  const allowed = status.data;
  return (
    <Row
      label={allowed === undefined ? "Screenshot" : allowed ? "Screenshot: allowed" : "Screenshot: not allowed"}
      hint={
        allowed === false
          ? "Without Screen Recording, moments are saved without a screenshot. Turn it on in System Settings, Privacy & Security, Screen Recording, then restart Muninn."
          : "Save moment adds a screenshot of the front window, and Claude reads it too"
      }
      error={error ?? (status.isError ? describeError(status.error) : undefined)}
    >
      {allowed === false && (
        <button className="st-btn" onClick={() => void request()}>
          Allow screenshots
        </button>
      )}
    </Row>
  );
}

/** Windows has no system calendar: the user pastes the calendar's secret ICS address. */
function CalendarFeedRow() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: ["calendar-status"],
    queryFn: () => commands.calendarStatus(),
    staleTime: 0,
  });
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);

  const refresh = () => client.invalidateQueries({ queryKey: ["calendar-status"] });

  const onSave = async () => {
    const url = value;
    // The address is a secret: it leaves React state right away, like the API key.
    setValue("");
    setBusy(true);
    setError(undefined);
    try {
      await commands.setCalendarFeed(url);
    } catch (e) {
      setError(describeError(e));
    }
    setBusy(false);
    await refresh();
  };

  const onRemove = async () => {
    setError(undefined);
    try {
      await commands.clearCalendarFeed();
    } catch (e) {
      setError(describeError(e));
    }
    await refresh();
  };

  const connected = status.data === "Authorized";
  return (
    <Row
      label="Calendar"
      hint={
        status.data === undefined
          ? "Checking…"
          : connected
            ? "Feed connected"
            : "Paste your calendar's secret ICS address. Google Calendar: Settings, your calendar, Integrate calendar, Secret address in iCal format. Outlook: Settings, Calendar, Shared calendars, Publish a calendar, ICS link."
      }
      error={error ?? (status.isError ? describeError(status.error) : undefined)}
    >
      {connected ? (
        <button className="st-link st-link--danger" onClick={() => void onRemove()}>
          Remove
        </button>
      ) : (
        <div className="st-inline">
          <input
            className="st-input st-input--mono"
            type="password"
            autoComplete="off"
            aria-label="Calendar ICS address"
            placeholder="https://…"
            value={value}
            disabled={busy}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && value.trim() !== "" && !busy) void onSave();
            }}
          />
          <button className="st-btn" onClick={() => void onSave()} disabled={busy || value.trim() === ""}>
            {busy ? "Checking…" : "Connect"}
          </button>
        </div>
      )}
    </Row>
  );
}

function CalendarRow() {
  const platform = usePlatform();
  return platform === "windows" ? <CalendarFeedRow /> : <SystemCalendarRow />;
}

function SystemCalendarRow() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: ["calendar-status"],
    queryFn: () => commands.calendarStatus(),
    // Re-read when the window gains focus: the user may have changed it in System Settings.
    staleTime: 0,
  });
  const [error, setError] = useState<string | undefined>(undefined);

  const connect = async () => {
    setError(undefined);
    try {
      await commands.connectCalendar();
    } catch (e) {
      setError(describeError(e));
    }
    await client.invalidateQueries({ queryKey: ["calendar-status"] });
  };

  const auth = status.data;
  return (
    <Row
      label="Calendar"
      hint={auth === undefined ? "Checking…" : CALENDAR_TEXT[auth]}
      error={error ?? (status.isError ? describeError(status.error) : undefined)}
    >
      {auth === "NotDetermined" && (
        <button className="st-btn" onClick={() => void connect()}>
          Connect calendar
        </button>
      )}
    </Row>
  );
}

const REMINDERS_TEXT: Record<CalAuth, string> = {
  NotDetermined: "Reminders not connected. Add to Reminders asks the first time, or connect it here",
  Authorized: "Reminders connected. Muninn only adds the actions you send, one click at a time",
  Denied: "Reminders access denied: allow it in System Settings > Privacy & Security > Reminders",
};

function RemindersRow() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: ["reminders-status"],
    queryFn: () => commands.remindersStatus(),
    // Re-read when the window gains focus: the user may have changed it in System Settings.
    staleTime: 0,
  });
  const [error, setError] = useState<string | undefined>(undefined);

  const connect = async () => {
    setError(undefined);
    try {
      await commands.connectReminders();
    } catch (e) {
      setError(describeError(e));
    }
    await client.invalidateQueries({ queryKey: ["reminders-status"] });
  };

  const auth = status.data;
  return (
    <Row
      label="Reminders"
      hint={auth === undefined ? "Checking…" : REMINDERS_TEXT[auth]}
      error={error ?? (status.isError ? describeError(status.error) : undefined)}
    >
      {auth === "NotDetermined" && (
        <button className="st-btn" onClick={() => void connect()}>
          Connect Reminders
        </button>
      )}
    </Row>
  );
}

// ---------- vocabulary ----------

function Vocabulary(props: { words: string[]; error?: string | undefined; onChange: (words: string[]) => Promise<boolean> }) {
  const [text, setText] = useState("");
  // How many of the first terms fit the transcriber's prompt (Rust owns the budget).
  const status = useQuery({
    queryKey: ["vocabulary-status", props.words],
    queryFn: () => commands.vocabularyStatus(props.words),
    enabled: props.words.length > 0,
  });
  const cut = status.data?.in_transcription ?? props.words.length;
  const add = async () => {
    const word = text.trim();
    if (word === "") return;
    // A pasted list is split by Rust (comma, semicolon, newline); duplicates are dropped there.
    if (props.words.some((w) => w.toLowerCase() === word.toLowerCase())) {
      setText("");
      return;
    }
    if (await props.onChange([...props.words, word])) setText("");
  };
  return (
    <div className="st-block">
      <div className="st-row__text">
        <span className="st-row__label">Vocabulary</span>
        <span className="st-row__hint">
          Names and terms spelled right in transcripts and summaries. Paste a list separated by commas or new
          lines.
          {cut < props.words.length &&
            ` The first ${cut} terms help transcription; all help summaries. Terms are kept in the order you added them.`}
        </span>
        {props.error !== undefined && <span className="st-row__error">{props.error}</span>}
      </div>
      {props.words.length > 0 && (
        <ul className="st-chips">
          {props.words.map((w, i) => (
            <li
              key={w}
              className={i < cut ? "st-chip" : "st-chip st-chip--summary-only"}
              title={i < cut ? undefined : "Helps summaries only: past the transcription limit"}
            >
              {w}
              <button
                className="st-chip__x"
                aria-label={`Remove ${w}`}
                onClick={() => void props.onChange(props.words.filter((x) => x !== w))}
              >
                ×
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="st-inline st-inline--fill">
        <input
          className="st-input st-input--grow"
          type="text"
          aria-label="Add a term"
          placeholder="Add a name or term"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onPaste={(e) => {
            // A text input flattens pasted newlines into spaces: turn them into commas first so a
            // pasted list stays a list (Rust splits on commas).
            const pasted = e.clipboardData.getData("text");
            if (!/[\r\n]/.test(pasted)) return;
            e.preventDefault();
            const flat = pasted.trim().replace(/\s*[\r\n]+\s*/g, ", ");
            setText((t) => (t.trim() === "" ? flat : `${t}, ${flat}`));
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") void add();
          }}
        />
        <button className="st-btn" onClick={() => void add()}>
          Add
        </button>
      </div>
    </div>
  );
}

// ---------- the window ----------

const LANGUAGES: readonly { value: Language; text: string }[] = [
  { value: "Sr", text: "Serbian" },
  { value: "En", text: "English" },
  { value: "Auto", text: "Auto" },
];

const CLAUDE_MODELS: { value: string; text: string }[] = [
  { value: "claude-sonnet-5-5", text: "Sonnet 5.5 (balanced)" },
  { value: "claude-opus-5-5", text: "Opus 5.5 (strongest)" },
  { value: "claude-haiku-5-5", text: "Haiku 5.5 (fastest)" },
];

const MOMENT_LENGTHS: readonly { value: string; text: string }[] = [
  { value: "60", text: "60 s" },
  { value: "90", text: "90 s" },
  { value: "180", text: "3 min" },
];

const ENGINES: readonly { value: Summarizer; title: string; text: string }[] = [
  {
    value: "Claude",
    title: "Claude",
    text: `Best quality. The transcript text is sent to Anthropic, audio never leaves ${THIS_COMPUTER}.`,
  },
  { value: "Ollama", title: "Local (Ollama)", text: `Nothing leaves ${THIS_COMPUTER}. Use for client and NDA calls.` },
];

// ---------- Vir (optional) ----------

const VIR_STATUS_KEY = ["vir-status"] as const;
const VIR_SEND_OPTIONS: readonly { value: VirSend; text: string }[] = [
  { value: "Everything", text: "Everything" },
  { value: "MeetingsOnly", text: "Meetings only" },
  { value: "IdeasOnly", text: "Ideas only" },
  { value: "Ask", text: "Ask each time" },
];

function clockTime(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

/** Vir is optional and never in the way of a note: this only shows what Rust reports. */
function VirIntegration(props: { settings: Settings_Serialize; errors: Errors; commit: Commit }) {
  const { settings: s, errors, commit } = props;
  const client = useQueryClient();
  const status = useQuery({ queryKey: VIR_STATUS_KEY, queryFn: () => commands.virStatus(), staleTime: 0 });
  const [checking, setChecking] = useState(false);
  const [detectError, setDetectError] = useState<string | undefined>(undefined);

  // Rust re-detects, sends and retries on its own: refetch the status, and the settings too
  // (a first detection switches Vir on).
  useEvent(events.virChanged, () => {
    void client.invalidateQueries({ queryKey: VIR_STATUS_KEY });
    void client.invalidateQueries({ queryKey: SETTINGS_KEY });
  });

  const recheck = useCallback(async () => {
    setChecking(true);
    setDetectError(undefined);
    try {
      client.setQueryData(VIR_STATUS_KEY, await commands.virDetect());
    } catch (e) {
      setDetectError(describeError(e));
    } finally {
      setChecking(false);
    }
  }, [client]);

  // Opening Settings looks again, so a Vir installed since launch shows up.
  useEffect(() => {
    void recheck();
  }, [recheck]);

  const v = status.data;
  const usable = v !== undefined && (v.detected || v.command_resolves);
  const queued = v?.queued ?? 0;
  const lastSync =
    v?.last_sync_ts == null ? "Never synced" : `Last sync ${clockTime(v.last_sync_ts)} · ${v.last_sync_title ?? ""}`;
  const found =
    v === undefined
      ? "Checking…"
      : v.detected
        ? `vir CLI found at ${v.vir_path ?? ""}${queued > 0 ? ` · ${queued} retry queued` : ""}`
        : `vir CLI not found${queued > 0 ? ` · ${queued} retry queued` : ""}`;

  return (
    <>
      <div className="st-row st-vir__head">
        <div className="st-vir__id">
          <span className="st-vir__tile" aria-hidden="true">
            V
          </span>
          <div className="st-row__text">
            <span className="st-row__label">
              Vir{" "}
              {v !== undefined && (
                <span className={v.detected ? "st-badge st-badge--ok" : "st-badge"}>
                  {v.detected ? "Detected" : "Not found"}
                </span>
              )}
            </span>
            <span className="st-row__hint">Optional. Sends each note to your Vir knowledge base.</span>
            {!usable && v !== undefined && (
              <span className="st-row__hint">Switch it on after Vir is installed, or fix the command under Advanced.</span>
            )}
            {errors["vir_enabled"] !== undefined && <span className="st-row__error">{errors["vir_enabled"]}</span>}
          </div>
        </div>
        <Switch
          label="Send notes to Vir"
          checked={s.vir_enabled === true}
          disabled={v !== undefined && !usable && s.vir_enabled !== true}
          onChange={(vir_enabled) => void commit("vir_enabled", { vir_enabled })}
        />
      </div>
      <Row label="Send" hint="Meetings, ideas and moments" error={errors["vir_send"]}>
        <select
          className="st-select"
          aria-label="Which notes go to Vir"
          value={s.vir_send}
          onChange={(e) => void commit("vir_send", { vir_send: e.target.value as VirSend })}
        >
          {VIR_SEND_OPTIONS.map((o) => (
            <option key={o.value} value={o.value}>
              {o.text}
            </option>
          ))}
        </select>
      </Row>
      <div className="st-row">
        <div className="st-row__text">
          <span className="st-row__label">{lastSync}</span>
          <span className="st-row__hint">{found}</span>
          {v?.last_error != null && <span className="st-row__error">{v.last_error}</span>}
          {(detectError ?? (status.isError ? describeError(status.error) : undefined)) !== undefined && (
            <span className="st-row__error">{detectError ?? describeError(status.error)}</span>
          )}
        </div>
        <div className="st-inline">
          {v?.detected === false && (
            <button className="st-btn" disabled={checking} onClick={() => void recheck()}>
              {checking ? "Checking…" : "Re-check"}
            </button>
          )}
          <button
            className="st-btn"
            disabled={v === undefined || v.busy || queued === 0}
            onClick={() => void commands.virRetryNow()}
          >
            {v?.busy === true ? "Sending…" : "Retry now"}
          </button>
        </div>
      </div>
      <p className="st-note">Notes are always saved in Muninn first. If Vir is off or fails, nothing is lost.</p>
      <details className="st-advanced">
        <summary>Advanced</summary>
        <Row
          label="Command"
          hint={
            <>
              <span className="st-mono">{"{file}"}</span> is replaced by the note&apos;s full path. The command is not run
              in a shell, so paths with spaces are safe. The default is a guess: check it against your Vir.
            </>
          }
          error={errors["vir_command"]}
        >
          <DebouncedText
            value={s.vir_command}
            label="Vir command"
            mono
            width={320}
            onCommit={(vir_command) => commit("vir_command", { vir_command })}
          />
        </Row>
      </details>
    </>
  );
}

export function Settings() {
  const { settings, error: loadError, save } = useSettings();
  const notes = useNotes("");
  const [errors, setErrors] = useState<Errors>({});
  const [theme, setTheme] = useTheme();

  const commit: Commit = useCallback(
    async (field, patch) => {
      try {
        await save(patch);
        setErrors((prev) => Object.fromEntries(Object.entries(prev).filter(([k]) => k !== field)));
        return true;
      } catch (e) {
        setErrors((prev) => ({ ...prev, [field]: describeError(e) }));
        return false;
      }
    },
    [save],
  );

  if (loadError) return <div className="settings"><p className="st-row__error">{describeError(loadError)}</p></div>;
  if (!settings) return <div className="settings"><p className="st-row__hint">Loading…</p></div>;
  const s = settings;

  const pickFolder = async () => {
    try {
      const picked = await commands.pickFolder();
      if (picked !== null) await commit("notes_folder", { notes_folder: picked });
    } catch (e) {
      setErrors((prev) => ({ ...prev, notes_folder: describeError(e) }));
    }
  };

  const folderMissing = notes.data?.folder_exists === false;
  const outsideVault = notes.data?.in_obsidian_vault === false;

  return (
    <div className="settings">
      <h1 className="st-title">Settings</h1>

      <Section title="Appearance">
        <Row label="Theme" hint={`System follows ${macOr("macOS", "Windows")} light or dark mode`}>
          <Segmented label="Theme" value={theme} options={THEME_OPTIONS} onChange={setTheme} />
        </Row>
      </Section>

      <Section title="Notes">
        <Row
          label="Notes folder"
          hint={<span className="st-mono">{s.notes_folder}</span>}
          error={errors["notes_folder"]}
        >
          <button className="st-btn" onClick={() => void pickFolder()}>
            Change…
          </button>
        </Row>
        {folderMissing && (
          <p className="st-warn">
            This folder does not exist yet. Muninn creates it when the first note is written.
          </p>
        )}
        {outsideVault && (
          <p className="st-warn">
            This folder is not inside an Obsidian vault, so Open in Obsidian will not work. In Obsidian choose
            Open folder as vault and pick this folder or one above it.
          </p>
        )}
        <Row label="Default language" error={errors["language"]}>
          <Segmented
            label="Default language"
            value={s.language}
            options={LANGUAGES}
            onChange={(language) => void commit("language", { language })}
          />
        </Row>
      </Section>

      <Section title="Summary">
        <fieldset className="st-engines">
          <legend className="st-visually-hidden">Summary engine</legend>
          {ENGINES.map((o) => (
            <label key={o.value} className="st-engine">
              <input
                type="radio"
                name="engine"
                checked={s.summarizer === o.value}
                onChange={() => void commit("summarizer", { summarizer: o.value })}
              />
              <span className="st-engine__text">
                <span className="st-row__label">{o.title}</span>
                <span className="st-row__hint">{o.text}</span>
              </span>
            </label>
          ))}
          {errors["summarizer"] !== undefined && <span className="st-row__error">{errors["summarizer"]}</span>}
        </fieldset>
        <ClaudeKeyRow />
        {s.summarizer === "Claude" && (
          <Row
            label="Claude model"
            hint="Used for summaries and for Huginn during calls. Sonnet is the balanced default; Opus thinks harder and costs more; Haiku is fastest and cheapest (check its Serbian on a real call)."
            error={errors["claude_model"]}
          >
            <select
              className="st-select"
              aria-label="Claude model"
              value={s.claude_model}
              onChange={(e) => void commit("claude_model", { claude_model: e.target.value })}
            >
              {CLAUDE_MODELS.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.text}
                </option>
              ))}
              {!CLAUDE_MODELS.some((o) => o.value === s.claude_model) && <option value={s.claude_model}>{s.claude_model}</option>}
            </select>
          </Row>
        )}
        {s.summarizer === "Ollama" && (
          <>
            <Row label="Ollama model" error={errors["ollama_model"]}>
              <DebouncedText
                value={s.ollama_model}
                label="Ollama model"
                mono
                width={200}
                onCommit={(ollama_model) => commit("ollama_model", { ollama_model })}
              />
            </Row>
            <Row
              label="Ollama URL"
              hint={ollamaRemoteWarning(s.ollama_url)}
              error={errors["ollama_url"]}
            >
              <DebouncedText
                value={s.ollama_url}
                label="Ollama URL"
                mono
                width={240}
                onCommit={(ollama_url) => commit("ollama_url", { ollama_url })}
              />
            </Row>
          </>
        )}
      </Section>

      <Section title="Recording">
        <MicrophoneRow
          current={s.mic_device}
          error={errors["mic_device"]}
          onChange={(mic_device) => void commit("mic_device", { mic_device })}
        />
        <ShortcutField
          label="Start / stop shortcut"
          shortcut={s.shortcut}
          error={errors["shortcut"]}
          onCommit={(shortcut) => commit("shortcut", { shortcut })}
        />
        <Row
          label="Delete audio after the note is saved"
          hint="Keeps only the transcript and summary. Only deletes after the transcript and the summary both succeeded. Off by default."
          error={errors["delete_audio_after_note"]}
        >
          <Switch
            label="Delete audio after the note is saved"
            checked={s.delete_audio_after_note}
            onChange={(delete_audio_after_note) => void commit("delete_audio_after_note", { delete_audio_after_note })}
          />
        </Row>
        <p className="st-warn st-warn--muted">
          Not active yet: for now Muninn keeps the audio whatever this is set to.
        </p>
        <Row
          label="Stormr: separate voices (Osoba 1, 2, …)"
          hint={`Stormr tells the other people on the call apart in the transcript. Runs on ${THIS_COMPUTER}; needs the speaker models from the model download. In the note they appear as Osoba 1, 2, … (person 1, 2, …). Off: everyone else is one label, “Oni” (them).`}
          error={errors["separate_voices"]}
        >
          <Switch
            label="Stormr: separate voices (Osoba 1, 2, …)"
            checked={s.separate_voices}
            onChange={(separate_voices) => void commit("separate_voices", { separate_voices })}
          />
        </Row>
        <Row
          label="Copy a recording notice when recording starts"
          hint="Online meetings only. Puts a short note on the clipboard so you can paste it in the call chat."
          error={errors["recording_notice"]}
        >
          <Switch
            label="Copy a recording notice when recording starts"
            checked={s.recording_notice}
            onChange={(recording_notice) => void commit("recording_notice", { recording_notice })}
          />
        </Row>
        {s.recording_notice && (
          <Row label="Notice text" error={errors["recording_notice_text"]}>
            <DebouncedText
              value={s.recording_notice_text}
              label="Notice text"
              width={320}
              onCommit={(recording_notice_text) => commit("recording_notice_text", { recording_notice_text })}
            />
          </Row>
        )}
        <Row label="Open at login" error={errors["open_at_login"]}>
          <Switch
            label="Open at login"
            checked={s.open_at_login}
            onChange={(open_at_login) => void commit("open_at_login", { open_at_login })}
          />
        </Row>
        <Row label="Show in Dock" hint="macOS only. Clicking the icon opens Meetings" error={errors["show_in_dock"]}>
          <Switch
            label="Show in Dock"
            checked={s.show_in_dock}
            onChange={(show_in_dock) => void commit("show_in_dock", { show_in_dock })}
          />
        </Row>
      </Section>

      <Section title="Capture">
        <Row
          label="Ask when a meeting is detected"
          hint="Mic in use by Zoom, Meet, Teams, FaceTime, or a calendar event with an address"
          error={errors["ask_on_meeting"]}
        >
          <Switch
            label="Ask when a meeting is detected"
            checked={s.ask_on_meeting}
            onChange={(ask_on_meeting) => void commit("ask_on_meeting", { ask_on_meeting })}
          />
        </Row>
        <CalendarRow />
        <RemindersRow />
        <Row
          label="Brief 10 minutes before a meeting"
          hint="A notification with your last notes and open commitments for a calendar call. Needs the calendar"
          error={errors["pre_meeting_brief"]}
        >
          <Switch
            label="Brief 10 minutes before a meeting"
            checked={s.pre_meeting_brief}
            onChange={(pre_meeting_brief) => void commit("pre_meeting_brief", { pre_meeting_brief })}
          />
        </Row>
        <ShortcutField
          label="Idea shortcut"
          hint="Records your microphone only; Muninn shapes it into a note in Ideas"
          shortcut={s.idea_shortcut}
          error={errors["idea_shortcut"]}
          onCommit={(idea_shortcut) => commit("idea_shortcut", { idea_shortcut })}
        />
        <ShortcutField
          label="Save moment shortcut"
          hint={`Works while watch mode is on (switch it on in the ${macOr("menu bar", "tray")} popover)`}
          shortcut={s.moment_shortcut}
          error={errors["moment_shortcut"]}
          onCommit={(moment_shortcut) => commit("moment_shortcut", { moment_shortcut })}
        />
        <Row
          label="Live transcript source"
          hint="Cloud: about 1 s behind instead of 7 to 12 s. Call audio goes to Speechmatics (EU) while recording. Needs a key in the Keychain. Applies from the next recording"
          error={errors["live_source"]}
        >
          <select
            className="st-input"
            aria-label="Live transcript source"
            value={s.live_source}
            onChange={(e) => void commit("live_source", { live_source: e.target.value === "Cloud" ? "Cloud" : "Local" })}
          >
            <option value="Local">On this Mac</option>
            <option value="Cloud">Speechmatics cloud</option>
          </select>
        </Row>
        {s.live_source === "Cloud" && s.recording_notice_text.toLowerCase().includes("stays on my mac") && (
          <p className="st-row__error">
            Your recording notice says audio stays on your Mac, but with the cloud live transcript call audio goes to
            Speechmatics (EU). Change the notice text so people are told the truth.
          </p>
        )}
        <SpeechmaticsKeyRow />
        <ShortcutField
          label="Ask Huginn shortcut"
          hint="During a meeting recording: Huginn reads the last minutes and your notes and suggests up to 3 things (Claude only). Takes effect from the next recording"
          shortcut={s.live_shortcut}
          error={errors["live_shortcut"]}
          onCommit={(live_shortcut) => commit("live_shortcut", { live_shortcut })}
        />
        <Row
          label="Live transcript"
          hint="A draft transcript in the notepad while a meeting records; the note is still made from the full recording. Applies from the next recording (the notepad's Transcript drawer switches it during a call)"
          error={errors["live_transcript"]}
        >
          <Switch
            label="Live transcript"
            checked={s.live_transcript}
            onChange={(live_transcript) => void commit("live_transcript", { live_transcript })}
          />
        </Row>
        {!IS_WINDOWS && <ScreenshotRow />}
        <Row
          label="Moment length"
          hint="How much system audio watch mode keeps in memory. Changing it empties the buffer."
          error={errors["moment_seconds"]}
        >
          <Segmented
            label="Moment length"
            value={String(s.moment_seconds)}
            options={MOMENT_LENGTHS}
            onChange={(v) => void commit("moment_seconds", { moment_seconds: Number(v) })}
          />
        </Row>
      </Section>

      <Section title="Your voice and words">
        <Row
          label="Your name"
          hint="Tells Huginn who “Ja” (your mic) is. Empty: notes just say “the user”."
          error={errors["user_name"]}
        >
          <DebouncedText
            value={s.user_name}
            label="Your name"
            width={200}
            onCommit={(user_name) => commit("user_name", { user_name })}
          />
        </Row>
        <Vocabulary
          words={s.vocabulary}
          error={errors["vocabulary"]}
          onChange={(vocabulary) => commit("vocabulary", { vocabulary })}
        />
      </Section>

      <Section title="Remembered voices">
        <RememberedVoices />
      </Section>

      <Section title="Integrations">
        <VirIntegration settings={s} errors={errors} commit={commit} />
      </Section>

      <Section title="Muninn & Huginn">
        <div className="st-about">
          <p>
            In Norse myth, Odin keeps two ravens. Every morning they fly out over the whole world, and
            every evening they come back, sit on his shoulders and tell him what they saw.
          </p>
          <p>
            <strong>Huginn</strong> is thought. <strong>Muninn</strong> is memory. In the old poem Odin
            says he worries that Huginn might not come back, but he worries more about Muninn.
          </p>
          <p>
            This app works the same way. <strong>Muninn</strong> remembers: it records the call,
            transcribes it on {THIS_COMPUTER} and keeps the notes, the transcript and your commitments.
            <strong> Huginn</strong> thinks: it writes the summary, rebuilds it around your own lines
            with Enhance notes, shapes ideas, and suggests what might be missing. Huginn uses Claude, or
            Ollama when nothing may leave {THIS_COMPUTER}.
          </p>
          <p className="st-about__quiet">Thought can be asked again. Memory is what you keep.</p>
        </div>
      </Section>
    </div>
  );
}
