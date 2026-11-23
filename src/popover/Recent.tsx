import { useQuery } from "@tanstack/react-query";
import { commands } from "../bindings";
import { formatRecent, formatTime } from "../shared/dates";
import { useNotes, useRefreshNotesOnDone } from "../shared/useNotes";

const SHOWN = 3;

/** "Next: <title> · Brief" for the next calendar call; nothing when there is none. */
export function NextBrief() {
  const next = useQuery({
    queryKey: ["brief", "next"],
    queryFn: () => commands.nextBriefEvent(),
    refetchInterval: 60_000,
  });
  const event = next.data;
  if (!event) return null;
  const when = new Date(event.start_iso);
  return (
    <button className="nextbrief" onClick={() => void commands.openBrief(event.event_id)}>
      <span className="nextbrief__text">
        Next: {event.title}
        {Number.isNaN(when.getTime()) ? "" : ` · ${formatTime(when)}`}
      </span>
      <span className="nextbrief__link">Brief</span>
    </button>
  );
}

/** The three newest meetings under the form, plus a link to the Meetings window. */
export function Recent() {
  const notes = useNotes("");
  useRefreshNotesOnDone();
  const items = (notes.data?.items ?? []).slice(0, SHOWN);
  const now = new Date();

  return (
    <div className="recent">
      <span className="recent__title">Recent</span>
      {items.length === 0 && (
        <p className="recent__empty">
          {notes.isPending ? "Loading…" : notes.data?.folder_exists === false ? "The notes folder does not exist yet." : "No meetings yet."}
        </p>
      )}
      {items.map((item) => (
        <button
          key={item.path}
          className="recent__item"
          onClick={() => void commands.openMeetings(item.path)}
        >
          <span className="recent__text">
            <span className="recent__name">{item.title}</span>
            <span className="recent__sub">
              {formatRecent(new Date(item.date_iso), now)} · {item.duration_min} min
            </span>
          </span>
          <span className="recent__chev" aria-hidden="true">
            ›
          </span>
        </button>
      ))}
      <button className="recent__all" onClick={() => void commands.openMeetings(null)}>
        All meetings →
      </button>
    </div>
  );
}
