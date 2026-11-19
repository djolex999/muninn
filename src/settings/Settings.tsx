import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { commands, type CalAuth, type Language, type Settings_Serialize, type Summarizer } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { useNotes } from "../shared/useNotes";
import { useSettings } from "../shared/useSettings";
import { captureShortcut, shortcutGlyphs } from "./shortcut";
import "./settings.css";

type Errors = Record<string, string>;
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

function Switch(props: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <input
      className="st-switch"
      type="checkbox"
      role="switch"
      aria-label={props.label}
      checked={props.checked}
      onChange={(e) => props.onChange(e.target.checked)}
    />
  );
}

// ---------- Claude API key ----------

function ClaudeKeyRow() {
  const client = useQueryClient();
  const has = useQuery({
    queryKey: ["has-claude-key"],
    queryFn: () => commands.hasClaudeKey(),
    staleTime: 0,
  });
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | undefined>(undefined);

  const refresh = () => client.invalidateQueries({ queryKey: ["has-claude-key"] });

  const onSave = async () => {
    const key = value;
    // The key leaves React state right away; only this call's local copy remains.
    setValue("");
    setEditing(false);
    setError(undefined);
    try {
      await commands.setClaudeKey(key);
    } catch (e) {
      setError(describeError(e));
    }
    await refresh();
  };

  const onRemove = async () => {
    setError(undefined);
    try {
      await commands.clearClaudeKey();
    } catch (e) {
      setError(describeError(e));
    }
    await refresh();
  };

  const stored = has.data === true;
  const checkError = has.isError ? describeError(has.error) : undefined;

  return (
    <Row
      label="Claude API key"
      hint={stored ? "Stored in Keychain" : "Not set. Stored in Keychain once you save it."}
      error={error ?? checkError}
    >
      {editing ? (
        <div className="st-inline">
          <input
            className="st-input st-input--mono"
            type="password"
            autoComplete="off"
            aria-label="Claude API key"
            placeholder="sk-ant-…"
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
          {stored && <span className="st-mask">sk-ant-••••••••</span>}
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

function CalendarRow() {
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

const MOMENT_LENGTHS: readonly { value: string; text: string }[] = [
  { value: "60", text: "60 s" },
  { value: "90", text: "90 s" },
  { value: "180", text: "3 min" },
];

const ENGINES: readonly { value: Summarizer; title: string; text: string }[] = [
  {
    value: "Claude",
    title: "Claude",
    text: "Best quality. The transcript text is sent to Anthropic, audio never leaves this Mac.",
  },
  { value: "Ollama", title: "Local (Ollama)", text: "Nothing leaves this Mac. Use for client and NDA calls." },
];

export function Settings() {
  const { settings, error: loadError, save } = useSettings();
  const notes = useNotes("");
  const [errors, setErrors] = useState<Errors>({});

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

  return (
    <div className="settings">
      <h1 className="st-title">Settings</h1>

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
            <Row label="Ollama URL" error={errors["ollama_url"]}>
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
        <Row label="Open at login" error={errors["open_at_login"]}>
          <Switch
            label="Open at login"
            checked={s.open_at_login}
            onChange={(open_at_login) => void commit("open_at_login", { open_at_login })}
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
        <ShortcutField
          label="Idea shortcut"
          hint="Records your microphone only; Muninn shapes it into a note in Ideas"
          shortcut={s.idea_shortcut}
          error={errors["idea_shortcut"]}
          onCommit={(idea_shortcut) => commit("idea_shortcut", { idea_shortcut })}
        />
        <ShortcutField
          label="Save moment shortcut"
          hint="Works while watch mode is on (switch it on in the menu bar popover)"
          shortcut={s.moment_shortcut}
          error={errors["moment_shortcut"]}
          onCommit={(moment_shortcut) => commit("moment_shortcut", { moment_shortcut })}
        />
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
        <Vocabulary
          words={s.vocabulary}
          error={errors["vocabulary"]}
          onChange={(vocabulary) => commit("vocabulary", { vocabulary })}
        />
      </Section>
    </div>
  );
}
