import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { commands, type DigestItem } from "../bindings";
import { describeError } from "../popover/useRecorder";
import {
  addDays,
  formatInstantDay,
  formatWeekRange,
  formatWeekday,
  meetingMeta,
  snippetParts,
} from "../shared/format";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";
import "./digest.css";

const SEARCH_LIMIT = 20;

function useDebounced<T>(value: T, ms: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const id = window.setTimeout(() => setDebounced(value), ms);
    return () => window.clearTimeout(id);
  }, [value, ms]);
  return debounced;
}

interface Props {
  onOpenNote: (path: string) => void;
  onOpenCommitments: () => void;
}

export function Digest({ onOpenNote, onOpenCommitments }: Props) {
  // null is "the current week"; the backend answers with the week's real Monday.
  const [weekStart, setWeekStart] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const q = useDebounced(search.trim(), 250);
  const indexError = useIndexRefresh();

  const digest = useQuery({
    queryKey: [INDEX_KEY, "digest", weekStart],
    queryFn: () => commands.weeklyDigest(weekStart),
  });
  const hits = useQuery({
    queryKey: [INDEX_KEY, "search", q],
    queryFn: () => commands.search(q, SEARCH_LIMIT),
    enabled: q !== "",
  });

  const d = digest.data;
  const searching = search.trim() !== "";
  const showIdeaMomentTiles = d !== undefined && (d.idea_count > 0 || d.moment_count > 0 || d.ideas.length > 0 || d.moments.length > 0);

  return (
    <main className="dg">
      <header className="dg__head">
        <div className="dg__titles">
          <div className="dg__range">
            <button
              className="dg__step"
              aria-label="Previous week"
              disabled={d === undefined}
              onClick={() => d && setWeekStart(addDays(d.week_start_iso, -7))}
            >
              ‹
            </button>
            <span className="dg__range-text">
              {d ? formatWeekRange(d.week_start_iso, d.week_end_iso) : " "}
            </span>
            <button
              className="dg__step"
              aria-label="Next week"
              disabled={d === undefined || d.is_current_week}
              onClick={() => d && setWeekStart(addDays(d.week_start_iso, 7))}
            >
              ›
            </button>
          </div>
          <h1 className="dg__title">Your week, remembered</h1>
        </div>
        <div className="dg__search">
          <label className="mt-visually-hidden" htmlFor="dg-search">
            Search everything
          </label>
          <input
            id="dg-search"
            type="search"
            placeholder="Search everything"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
      </header>

      {indexError !== null && <p className="dg__note">Could not read the notes folder: {indexError}</p>}

      {searching ? (
        <section className="dg__results" aria-label="Search results">
          {hits.isError && <p className="dg__note">{describeError(hits.error)}</p>}
          {hits.isSuccess && q !== "" && hits.data.length === 0 && (
            <p className="dg__note">No notes match “{q}”.</p>
          )}
          {hits.data?.map((h) => (
            <button key={h.path} className="dg__hit" onClick={() => onOpenNote(h.path)}>
              <span className="dg__hit-top">
                <span className="dg__hit-title">{h.title}</span>
                <span className="dg__hit-date">{formatInstantDay(h.date_iso)}</span>
              </span>
              <span className="dg__hit-snippet">
                {snippetParts(h.snippet).map((p, i) =>
                  p.match ? <mark key={i}>{p.text}</mark> : <span key={i}>{p.text}</span>,
                )}
              </span>
            </button>
          ))}
        </section>
      ) : (
        <>
          {digest.isError && <p className="dg__note">{describeError(digest.error)}</p>}
          {d && (
            <>
              <div className={showIdeaMomentTiles ? "dg__tiles" : "dg__tiles dg__tiles--two"}>
                <Tile value={d.meeting_count} label="meetings" />
                {showIdeaMomentTiles && <Tile value={d.idea_count} label="ideas" />}
                {showIdeaMomentTiles && <Tile value={d.moment_count} label="moments" />}
                <button className="dg__tile dg__tile--link" onClick={onOpenCommitments}>
                  <span className="dg__tile-value">{d.open_commitments}</span>
                  <span className="dg__tile-label">open commitments →</span>
                </button>
              </div>

              {(d.ideas.length > 0 || d.moments.length > 0) && (
                <div className="dg__cols">
                  {d.ideas.length > 0 && <ItemList title="Ideas" items={d.ideas} onOpen={onOpenNote} />}
                  {d.moments.length > 0 && <ItemList title="Moments" items={d.moments} onOpen={onOpenNote} />}
                </div>
              )}

              <section className="dg__section">
                <h2 className="dg__h2">Meetings</h2>
                {d.meetings.length === 0 ? (
                  <p className="dg__note">No meetings this week.</p>
                ) : (
                  <div className="dg__meetings">
                    {d.meetings.map((m) => (
                      <button key={m.path} className="dg__meeting" onClick={() => onOpenNote(m.path)}>
                        <span className="dg__meeting-title">{m.title}</span>
                        <span className="dg__meeting-meta">{meetingMeta(m)}</span>
                      </button>
                    ))}
                  </div>
                )}
              </section>
            </>
          )}
        </>
      )}
    </main>
  );
}

function Tile({ value, label }: { value: number; label: string }) {
  return (
    <div className="dg__tile">
      <span className="dg__tile-value">{value}</span>
      <span className="dg__tile-label">{label}</span>
    </div>
  );
}

function ItemList(props: { title: string; items: DigestItem[]; onOpen: (path: string) => void }) {
  return (
    <section className="dg__section dg__col">
      <h2 className="dg__h2">{props.title}</h2>
      <div className="dg__list">
        {props.items.map((it) => (
          <button key={it.path} className="dg__item" onClick={() => props.onOpen(it.path)}>
            <span className="dg__item-title">{it.title}</span>
            <span className="dg__item-day">{formatWeekday(it.date_iso)}</span>
          </button>
        ))}
      </div>
    </section>
  );
}
