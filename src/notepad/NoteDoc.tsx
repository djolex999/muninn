import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { commands, type NoteView_Serialize, type ParsedNoteLine_Serialize, type Tag } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatLongDate } from "../shared/dates";
import { NOTES_KEY } from "../shared/useNotes";
import { formatClock } from "./hooks";
import {
  groupByLine,
  groupBySection,
  lineAtOrBefore,
  stripMarkers,
  type LineGroup,
  type SummaryItem,
} from "./groupByLine";

const NOTE_KEY = "notepad-note";

/**
 * Note Markdown is model output: a remote `![](https://…)` would load when shown, and a link would
 * navigate the webview. Images are dropped and links render as plain text.
 */
export const SAFE_MARKDOWN_COMPONENTS: Components = {
  img: () => null,
  a: ({ children }) => <span>{children}</span>,
};

type View = "mine" | "enhanced" | "transcript";

const TAG_LABEL: Record<Tag, string> = { Action: "Action", Decision: "Decision", Question: "Question" };

/** True when the summary has a ticked action line (`- [x] ...`), which a rerun rewrites. */
export function hasTickedAction(summaryMd: string): boolean {
  return /^ *[-*] \[[xX]\] /m.test(summaryMd);
}

/** Shown before a rerun of a note with ticked actions. */
export const RERUN_WARNING =
  "This rewrites the summary and actions. Ticks and your own added lines carry over; the note as it is now is saved as a hidden .bak file first.";

function FlagIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M4 22V4a1 1 0 0 1 1-1h13l-3 5 3 5H5" />
    </svg>
  );
}

function TagChip({ tag }: { tag: Tag | null }) {
  return tag === null ? null : <span className="np-tag">{TAG_LABEL[tag]}</span>;
}

/** `mm:ss` as a link: jumps to the transcript at that time. */
function TimeLink({ seconds, onJump }: { seconds: number; onJump: (s: number) => void }) {
  return (
    <button className="np-time" onClick={() => onJump(seconds)} title="Show in the transcript">
      {formatClock(seconds)}
    </button>
  );
}

function ItemView({ item }: { item: SummaryItem }) {
  if (item.checkbox !== null) {
    return (
      <label className="np-item np-item--check">
        <input type="checkbox" checked={item.checkbox === "done"} readOnly disabled />
        <span>{item.text}</span>
      </label>
    );
  }
  if (item.quote) return <blockquote className="np-item np-item--quote">{item.text}</blockquote>;
  return <p className="np-item">{item.text}</p>;
}

function LineBlock({ group, onJump }: { group: LineGroup; onJump: (s: number) => void }) {
  const { line, items } = group;
  const moment = line.kind === "Moment";
  return (
    <section className="np-block">
      <div className="np-block__head">
        <span className="np-block__text">
          {moment && <FlagIcon />}
          {moment ? `Marked moment${line.text === "" ? "" : `: ${line.text}`}` : line.text}
        </span>
        <TagChip tag={line.tag} />
        <TimeLink seconds={line.ts_s} onJump={onJump} />
      </div>
      {items.map((item, i) => (
        <ItemView key={i} item={item} />
      ))}
    </section>
  );
}

function MyNotesOnly({ notes, onJump }: { notes: readonly ParsedNoteLine_Serialize[]; onJump: (s: number) => void }) {
  if (notes.length === 0) {
    return <p className="np-empty">You did not write any notes during this meeting.</p>;
  }
  return (
    <div className="np-mine">
      {notes.map((l, i) => (
        <div key={i} className="np-row np-row--read">
          <TimeLink seconds={l.ts_s} onJump={onJump} />
          {l.kind === "Moment" ? (
            <span className="np-moment">
              <FlagIcon /> Moment
            </span>
          ) : null}
          <span className="np-block__text">{l.text}</span>
          <TagChip tag={l.tag} />
        </div>
      ))}
    </div>
  );
}

function Enhanced({ note, onJump }: { note: NoteView_Serialize; onJump: (s: number) => void }) {
  const grouped = useMemo(() => groupByLine(note.summary_md, note.my_notes), [note.summary_md, note.my_notes]);

  if (note.my_notes.length === 0) {
    // A plain note: the whole summary, grey, under one heading.
    return (
      <section className="np-plain">
        <h2 className="np-sub">Summary</h2>
        <div className="np-secondary">
          <Markdown remarkPlugins={[remarkGfm]} components={SAFE_MARKDOWN_COMPONENTS}>{stripMarkers(note.summary_md)}</Markdown>
        </div>
      </section>
    );
  }

  return (
    <div className="np-enhanced">
      {!grouped.hasMarkers && (
        <p className="np-hint">
          Muninn did not link anything to your lines (the summary failed or has no markers). Use
          “Enhance notes” to build it again around them.
        </p>
      )}
      {grouped.lines.map((g) => (
        <LineBlock key={g.index} group={g} onJump={onJump} />
      ))}
      {grouped.unmarked.length > 0 && (
        <section className="np-also">
          <h2 className="np-sub">Also discussed (you didn&apos;t note it)</h2>
          {groupBySection(grouped.unmarked).map((s, i) => (
            <div key={i} className="np-also__section">
              {s.section !== null && <h3 className="np-also__title">{s.section}</h3>}
              {s.items.map((item, j) => (
                <ItemView key={j} item={item} />
              ))}
            </div>
          ))}
        </section>
      )}
    </div>
  );
}

function Transcript({ note, hit }: { note: NoteView_Serialize; hit: number | null }) {
  const hitRef = useRef<HTMLParagraphElement | null>(null);
  useEffect(() => {
    hitRef.current?.scrollIntoView({ block: "center" });
  }, [hit]);
  if (note.transcript.length === 0) return <p className="np-empty">This note has no transcript.</p>;
  return (
    <div className="np-transcript">
      {note.transcript.map((l, i) => (
        <p key={i} ref={i === hit ? hitRef : undefined} className={i === hit ? "np-tline np-tline--hit" : "np-tline"}>
          {l.ts !== "" && <span className="np-tline__ts">[{l.ts}]</span>} {l.speaker !== "" && <strong>{l.speaker}:</strong>}{" "}
          {l.text}
        </p>
      ))}
    </div>
  );
}

/** A finished note as a document: my lines first, Muninn's additions in grey. */
export function NoteDoc({ path, onMoved }: { path: string; onMoved: (path: string) => void }) {
  const client = useQueryClient();
  const note = useQuery({ queryKey: [NOTE_KEY, path], queryFn: () => commands.getNote(path) });
  const [view, setView] = useState<View>("enhanced");
  const [hit, setHit] = useState<number | null>(null);
  const [confirming, setConfirming] = useState(false);

  const rerun = useMutation({
    mutationFn: () => commands.rerunSummary(path, null),
    onSuccess: async ({ note_path }) => {
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
      // A note without a title got one, and a new file name with it.
      if (note_path !== path) {
        onMoved(note_path);
        return;
      }
      await client.invalidateQueries({ queryKey: [NOTE_KEY, path] });
      setView("enhanced");
    },
  });

  if (note.isPending) return <p className="np-empty">Loading…</p>;
  if (note.isError) return <p className="np-error np-empty">{describeError(note.error)}</p>;
  const n = note.data;

  const hasMarkers = groupByLine(n.summary_md, n.my_notes).hasMarkers;
  const jump = (seconds: number) => {
    setHit(lineAtOrBefore(n.transcript.map((l) => l.ts), seconds));
    setView("transcript");
  };
  // "Show my notes only" / "Enhance notes": the same button, one or the other.
  const showMineOnly = view === "enhanced" && hasMarkers;
  const onToggle = () => {
    if (showMineOnly) setView("mine");
    else if (hasMarkers) setView("enhanced");
    else if (hasTickedAction(n.summary_md)) setConfirming(true);
    else rerun.mutate();
  };
  const confirmRerun = () => {
    setConfirming(false);
    rerun.mutate();
  };

  const tabs: { id: View; label: string }[] = [
    { id: "mine", label: "My notes" },
    { id: "enhanced", label: "Enhanced" },
    { id: "transcript", label: "Transcript" },
  ];

  return (
    <div className="np">
      <div className="np-bar">
        <div className="np-tabs" role="tablist" aria-label="View">
          {tabs.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={view === t.id}
              className={view === t.id ? "np-tab np-tab--on" : "np-tab"}
              onClick={() => setView(t.id)}
            >
              {t.label}
            </button>
          ))}
        </div>
        <button className={showMineOnly ? "np-btn" : "np-btn np-btn--primary"} onClick={onToggle} disabled={rerun.isPending}>
          {rerun.isPending ? "Summarizing…" : showMineOnly ? "Show my notes only" : "Enhance notes"}
        </button>
      </div>

      <header className="np-head">
        <h1 className="np-title">{n.title}</h1>
        <div className="np-chips">
          <span className="np-chip-meta">{formatLongDate(new Date(n.date_iso))}</span>
          <span className="np-chip-meta">Me + Others</span>
          <span className="np-chip-meta">{n.duration_min} min</span>
          {n.my_notes.length > 0 && <span className="np-chip-meta">{n.my_notes.length} of your lines</span>}
        </div>
        {confirming && (
          <div className="np-confirm" role="alertdialog" aria-label="Enhance notes?">
            <p>{RERUN_WARNING}</p>
            <button className="np-btn np-btn--primary" onClick={confirmRerun}>
              Enhance anyway
            </button>{" "}
            <button className="np-btn" onClick={() => setConfirming(false)}>
              Cancel
            </button>
          </div>
        )}
        {rerun.isError && <p className="np-error">{describeError(rerun.error)}</p>}
      </header>

      <main className="np-doc" lang={n.language === "en" ? "en" : "sr"}>
        {view === "mine" && <MyNotesOnly notes={n.my_notes} onJump={jump} />}
        {view === "enhanced" && <Enhanced note={n} onJump={jump} />}
        {view === "transcript" && <Transcript note={n} hit={hit} />}
      </main>

      <footer className="np-foot">
        <div className="np-pill">
          <span className="np-pill__time">Ended · {n.duration_min} min</span>
          <button className="np-pill__btn" onClick={() => setView("transcript")}>
            Transcript
          </button>
        </div>
      </footer>
    </div>
  );
}
