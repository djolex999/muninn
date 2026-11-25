import { useEffect, useState } from "react";
import { commands, events, type Brief_Serialize, type LiveItem, type LiveKind, type Tag } from "../bindings";
import { useEvent } from "./hooks";

const KIND_LABEL: Record<LiveKind, string> = {
  CatchUp: "Catch-up",
  OpenQuestion: "Open question",
  Promise: "Promise",
  Reminder: "Reminder",
};

/** "Add to notes" tags a promise as an Action and an open question as a Question. */
const KIND_TAG: Record<LiveKind, Tag | null> = {
  CatchUp: null,
  OpenQuestion: "Question",
  Promise: "Action",
  Reminder: null,
};

interface Card {
  id: string;
  item: LiveItem;
  state: "new" | "added";
}

interface Props {
  /** Called after "Add to notes" so the notepad reloads its lines from Rust. */
  onAdded: () => void;
}

/**
 * Huginn on demand (spec 2026-11-24, P2). Answers come through the `liveHuginn` event, so a ⌘⇧J
 * press from another app shows here too. Nothing reaches the note without "Add to notes".
 */
export function HuginnStrip({ onAdded }: Props) {
  const [cards, setCards] = useState<Card[]>([]);
  const [thinking, setThinking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [empty, setEmpty] = useState(false);
  const [presses, setPresses] = useState(0);
  const [cost, setCost] = useState(0);
  const [historyOnly, setHistoryOnly] = useState(false);

  // A notepad opened mid-call (or after a ⌘⇧J while it was closed) gets the answers so far.
  useEffect(() => {
    let cancelled = false;
    void commands.liveHuginnState().then(
      (st) => {
        if (cancelled) return;
        setCards(st.items.map((item) => ({ id: crypto.randomUUID(), item, state: "new" as const })));
        setPresses(st.presses);
        setCost(st.cost_usd ?? 0);
        setHistoryOnly(!st.transcript_available);
      },
      () => undefined,
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEvent(events.liveHuginn, (e) => {
    setThinking(e.thinking);
    setPresses(e.presses);
    setCost(e.cost_usd ?? 0);
    if (e.thinking) {
      setError(null);
      setEmpty(false);
      return;
    }
    setError(e.error ?? null);
    const items = e.answer?.items ?? [];
    setEmpty(e.answer !== null && e.answer !== undefined && items.length === 0);
    if (e.answer) setHistoryOnly(!e.answer.transcript_available);
    if (items.length > 0) {
      const fresh = items.map((item) => ({ id: crypto.randomUUID(), item, state: "new" as const }));
      setCards((prev) => [...fresh, ...prev]);
    }
  });

  const addToNotes = (card: Card) => {
    commands.notepadUpsertLine(crypto.randomUUID(), card.item.text, KIND_TAG[card.item.kind]).then(() => {
      setCards((prev) => prev.map((c) => (c.id === card.id ? { ...c, state: "added" } : c)));
      onAdded();
    }, (e: unknown) => setError(String(e)));
  };

  const dismiss = (id: string) => setCards((prev) => prev.filter((c) => c.id !== id));

  if (!thinking && cards.length === 0 && error === null && !empty && presses === 0) return null;

  return (
    <section className="np-huginn" aria-label="Huginn">
      {thinking && <p className="np-huginn__status">Huginn is thinking…</p>}
      {error !== null && <p className="np-error">{error}</p>}
      {empty && !thinking && <p className="np-huginn__status">Nothing worth saying right now.</p>}
      {historyOnly && !thinking && presses > 0 && (
        <p className="np-huginn__status">No live transcript, notes are from your history only.</p>
      )}
      {cards.map((c) => (
        <article key={c.id} className="np-huginn__card" lang="sr">
          <span className="np-huginn__kind">{KIND_LABEL[c.item.kind]}</span>
          <p className="np-huginn__text">{c.item.text}</p>
          <div className="np-huginn__actions">
            {c.state === "added" ? (
              <span className="np-huginn__added">Added to notes</span>
            ) : (
              <button className="np-huginn__btn" onClick={() => addToNotes(c)}>
                Add to notes
              </button>
            )}
            <button className="np-huginn__btn np-huginn__btn--quiet" onClick={() => dismiss(c.id)}>
              Dismiss
            </button>
          </div>
        </article>
      ))}
      {presses > 0 && (
        <p className="np-huginn__cost">
          {presses} {presses === 1 ? "ask" : "asks"} · ~${cost.toFixed(2)} this call
        </p>
      )}
    </section>
  );
}

/** Rust finds the recording's calendar event just after the start; ask again once if needed. */
const BRIEF_RETRY_MS = 8_000;

/** The brief of the event this recording belongs to, collapsed, at the top. No LLM call. */
export function BriefRow() {
  const [brief, setBrief] = useState<Brief_Serialize | null>(null);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    let cancelled = false;
    // No calendar access, no event or the brief setting off: simply no row.
    const load = (retry: boolean) =>
      commands.currentBrief().then(
        (b) => {
          if (cancelled) return;
          if (b === null && retry) window.setTimeout(() => void load(false), BRIEF_RETRY_MS);
          else setBrief(b);
        },
        () => undefined,
      );
    void load(true);
    return () => {
      cancelled = true;
    };
  }, []);

  if (brief === null || (brief.notes.length === 0 && brief.commitments.length === 0)) return null;

  return (
    <section className="np-brief">
      <button className="np-brief__toggle" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        Brief: {brief.notes.length} {brief.notes.length === 1 ? "note" : "notes"}, {brief.commitments.length} open{" "}
        {brief.commitments.length === 1 ? "commitment" : "commitments"}
      </button>
      {open && (
        <div className="np-brief__body" lang="sr">
          {brief.notes.map((n) => (
            <p key={n.path}>
              {n.title} <span className="np-brief__meta">{n.date_iso.slice(0, 10)}</span>
            </p>
          ))}
          {brief.commitments.map((c) => (
            <p key={`${c.note_path}-${c.line_no}`}>
              ☐ {c.text} <span className="np-brief__meta">{c.note_title}</span>
            </p>
          ))}
          {brief.questions.map((q) => (
            <p key={q}>? {q}</p>
          ))}
        </div>
      )}
    </section>
  );
}
