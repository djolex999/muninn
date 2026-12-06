import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { commands, type AppError, type Commitment_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatLongDate } from "../shared/dates";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";

const rowKey = (c: Commitment_Serialize) => `${c.note_path}:${c.line_no}`;

function isStale(e: unknown): boolean {
  return (e as Partial<AppError> | null)?.kind === "StaleAction";
}

function dateLabel(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : formatLongDate(d);
}

/**
 * The brief before a call: related notes, open commitments, open questions. `eventId` null means
 * the next upcoming call.
 */
export function BriefPane({
  eventId,
  onPick,
  onOpenNote,
}: {
  eventId: string | null;
  /** Show the brief for another upcoming call (null: the next one). */
  onPick: (eventId: string | null) => void;
  onOpenNote: (path: string) => void;
}) {
  const client = useQueryClient();
  const indexError = useIndexRefresh();
  const [notice, setNotice] = useState<string | null>(null);
  const brief = useQuery({
    queryKey: [INDEX_KEY, "brief", eventId],
    queryFn: () => commands.getBrief(eventId),
    // The next call changes as time passes.
    refetchInterval: eventId === null ? 60_000 : false,
  });

  const tick = useMutation({
    mutationFn: (c: Commitment_Serialize) => commands.tickCommitment(c.note_path, c.line_no, c.text, true),
    onMutate: () => setNotice(null),
    onError: (e) =>
      setNotice(
        isStale(e)
          ? "That item changed in the note, so the brief was refreshed. Tick it again if it is still there."
          : `Could not update the note: ${describeError(e)}`,
      ),
    onSettled: () => client.invalidateQueries({ queryKey: [INDEX_KEY] }),
  });

  const data = brief.data;
  // The calls of the next 7 days to pick from, and whether the calendar is connected at all.
  const upcoming = useQuery({
    queryKey: [INDEX_KEY, "brief", "upcoming"],
    queryFn: () => commands.upcomingCalls(),
    refetchInterval: 60_000,
  });
  const calendar = useQuery({ queryKey: ["calendar-status"], queryFn: () => commands.calendarStatus() });
  const connected = calendar.data === "Authorized";
  const calls = upcoming.data ?? [];
  const shownId = data?.event_id ?? null;

  return (
    <main className="mt-brief">
      <header className="mt-brief__head">
        <h1 className="mt-brief__title">{data ? data.title : "Brief"}</h1>
        {data && (
          <p className="mt-brief__sub">
            {dateLabel(data.start_iso)}
            {data.attendees.length > 0 && ` · ${data.attendees.join(", ")}`}
          </p>
        )}
      </header>

      {calls.length > 1 && (
        <nav className="mt-brief__calls" aria-label="Upcoming calls">
          {calls.map((c) => (
            <button
              key={c.event_id}
              type="button"
              className="mt-brief__call"
              aria-pressed={c.event_id === shownId}
              onClick={() => onPick(c.event_id)}
            >
              <span className="mt-brief__call-title">{c.title}</span>
              <span className="mt-brief__call-date">{dateLabel(c.start_iso)}</span>
            </button>
          ))}
        </nav>
      )}

      {indexError !== null && <p className="mt-error">Could not read the notes folder: {indexError}</p>}
      {brief.isPending && <p className="mt-hint">Reading your notes…</p>}
      {brief.isError && <p className="mt-error">{describeError(brief.error)}</p>}
      {notice !== null && (
        <p className="mt-hint" role="status">
          {notice}
        </p>
      )}
      {brief.isSuccess && data === null && (
        <p className="mt-hint">
          {eventId !== null
            ? "That event is no longer in your calendar."
            : calendar.isSuccess && !connected
              ? "Your calendar is not connected. Connect it in Settings, then allow Muninn in System Settings > Privacy & Security > Calendars."
              : "No call in the next 7 days. Brief shows events with a video link (Meet, Zoom, Teams) or invited people; solo blocks like reminders are skipped."}
        </p>
      )}

      {data && data.notes.length === 0 && data.commitments.length === 0 && (
        <p className="mt-hint">Nothing in your notes relates to this meeting yet.</p>
      )}

      {data && data.notes.length > 0 && (
        <section className="mt-brief__section">
          <h2 className="mt-brief__h">Last related notes</h2>
          <ul className="mt-brief__list">
            {data.notes.map((n) => (
              <li key={n.path}>
                <button type="button" className="mt-brief__note" onClick={() => onOpenNote(n.path)}>
                  <span className="mt-brief__note-title">{n.title}</span>
                  <span className="mt-brief__note-date">{dateLabel(n.date_iso)}</span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {data && data.commitments.length > 0 && (
        <section className="mt-brief__section">
          <h2 className="mt-brief__h">Open commitments</h2>
          <ul className="mt-brief__list" lang="sr">
            {data.commitments.map((c) => (
              <li key={rowKey(c)} className="mt-brief__row">
                <input
                  type="checkbox"
                  aria-label="Mark done"
                  checked={false}
                  disabled={tick.isPending}
                  onChange={() => tick.mutate(c)}
                />
                <span className="mt-brief__text">{c.text}</span>
                <button type="button" className="mt-brief__from" onClick={() => onOpenNote(c.note_path)}>
                  {c.note_title}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {data && data.questions.length > 0 && (
        <section className="mt-brief__section">
          <h2 className="mt-brief__h">Open questions</h2>
          <ul className="mt-brief__list" lang="sr">
            {data.questions.map((q) => (
              <li key={q} className="mt-brief__q">
                {q}
              </li>
            ))}
          </ul>
        </section>
      )}
    </main>
  );
}
