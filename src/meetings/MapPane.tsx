import { useCallback, useEffect, useState } from "react";
import { commands, type MapCenter, type MapOpenItem, type MapView } from "../bindings";
import { describeError } from "../popover/useRecorder";

interface Props {
  onOpenNote: (path: string) => void;
  onOpenCommitments: () => void;
  /** "+N more" meetings: the Meetings list, searched for this name (a text match). */
  onSearchMeetings: (text: string) => void;
}

const W = 760;
const ROW = 68;
const TOP = 84;
const COL_W = 250;
const LEFT_X = 16;
const RIGHT_X = W - COL_W - 16;
const CENTER_W = 160;

function cut(s: string, max: number): string {
  return s.length <= max ? s : `${s.slice(0, max - 1)}…`;
}

function shortDate(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

function openLabel(o: MapOpenItem): string {
  return o.kind === "Question" ? `? ${o.text}` : o.text;
}

/**
 * The meeting map (spec 2026-11-26): one person or hand-set project in the middle, their newest
 * meetings on the left, what is still open with them on the right. Built from the index only.
 */
export function MapPane({ onOpenNote, onOpenCommitments, onSearchMeetings }: Props) {
  const [query, setQuery] = useState("");
  const [centers, setCenters] = useState<MapCenter[]>([]);
  const [center, setCenter] = useState<MapCenter | null>(null);
  const [view, setView] = useState<MapView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);

  // Search, debounced; with nothing chosen yet the newest center opens.
  useEffect(() => {
    let cancelled = false;
    const id = window.setTimeout(() => {
      commands.mapCenters(query).then(
        (list) => {
          if (cancelled) return;
          setCenters(list);
          setLoaded(true);
          setCenter((c) => c ?? list[0] ?? null);
        },
        (e: unknown) => setError(describeError(e)),
      );
    }, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(id);
    };
  }, [query]);

  const load = useCallback((c: MapCenter) => {
    commands.mapFor(c).then(
      (v) => {
        setView(v);
        setError(null);
      },
      (e: unknown) => setError(describeError(e)),
    );
  }, []);

  useEffect(() => {
    if (center !== null) load(center);
  }, [center, load]);

  const focus = (name: string, kind: MapCenter["kind"] = "Person") => setCenter({ kind, name, meetings: 0 });

  const tick = (o: MapOpenItem) => {
    if (o.kind !== "Action" || o.line_no == null || o.action_text == null || center === null) {
      onOpenNote(o.note_path);
      return;
    }
    commands.tickCommitment(o.note_path, o.line_no, o.action_text, true).then(() => load(center), (e: unknown) => setError(describeError(e)));
  };

  const rows = view === null ? 1 : Math.max(view.meetings.length, view.open.length, 1);
  const height = TOP + rows * ROW + 24;
  const cy = TOP + (rows * ROW) / 2;
  const cx = W / 2;
  const rowY = (i: number) => TOP + i * ROW + ROW / 2;

  return (
    <main className="mt-map">
      <header className="mt-map__head">
        <h1 className="mt-map__title">Map</h1>
        <input
          className="mt-map__search"
          type="search"
          placeholder="Nevena, Game Jam…"
          aria-label="Find a person or project"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </header>

      {query !== "" && centers.length > 0 && (
        <div className="mt-map__results">
          {centers.map((c) => (
            <button key={`${c.kind}-${c.name}`} className="mt-map__result" onClick={() => setCenter(c)}>
              {c.name} <span className="mt-map__muted">{c.meetings}</span>
            </button>
          ))}
        </div>
      )}

      {error !== null && <p className="mt-map__error">{error}</p>}

      {loaded && centers.length === 0 && query === "" && (
        <p className="mt-map__empty">
          Names come from calendar invites and voices you renamed after a call. None yet.
        </p>
      )}

      {view !== null && (
        <svg className="mt-map__svg" viewBox={`0 0 ${W} ${height}`} role="img" aria-label={`Map of ${view.center.name}`}>
          {view.project != null && (
            <>
              <line className="mt-map__edge" x1={cx} y1={56} x2={cx} y2={cy - 28} />
              <g className="mt-map__node mt-map__node--center" onClick={() => focus(view.project ?? "", "Project")}>
                <rect x={cx - 80} y={12} width={160} height={44} rx={8} />
                <text x={cx} y={34} textAnchor="middle" dominantBaseline="central">
                  {cut(view.project ?? "", 20)}
                </text>
              </g>
            </>
          )}

          {view.meetings.map((m, i) => (
            <line key={`e-m-${m.path}`} className="mt-map__edge" x1={cx - CENTER_W / 2} y1={cy} x2={LEFT_X + COL_W} y2={rowY(i)} />
          ))}
          {view.open.map((o, i) => (
            <line key={`e-o-${o.note_path}-${i}`} className="mt-map__edge" x1={cx + CENTER_W / 2} y1={cy} x2={RIGHT_X} y2={rowY(i)} />
          ))}

          <g className="mt-map__node mt-map__node--center">
            <rect x={cx - CENTER_W / 2} y={cy - 28} width={CENTER_W} height={56} rx={8} />
            <text x={cx} y={cy - 8} textAnchor="middle" dominantBaseline="central" className="mt-map__strong">
              {cut(view.center.name, 20)}
            </text>
            <text x={cx} y={cy + 12} textAnchor="middle" dominantBaseline="central" className="mt-map__muted">
              {view.center.meetings} {view.center.meetings === 1 ? "meeting" : "meetings"}
            </text>
          </g>

          {view.meetings.map((m, i) => {
            const y = rowY(i);
            let chipX = LEFT_X + 12;
            return (
              <g key={m.path}>
                <g className="mt-map__node mt-map__node--meeting" onClick={() => onOpenNote(m.path)}>
                  <rect x={LEFT_X} y={y - 26} width={COL_W} height={52} rx={8} />
                  <text x={LEFT_X + 12} y={y - 10} dominantBaseline="central">
                    {cut(m.title, 22)} · {shortDate(m.date_iso)}
                  </text>
                </g>
                {m.people.slice(0, 3).map((p) => {
                  const x = chipX;
                  chipX += Math.min(p.length, 14) * 7 + 18;
                  return (
                    <text key={p} x={x} y={y + 12} dominantBaseline="central" className="mt-map__chip" onClick={() => focus(p)}>
                      {cut(p, 14)}
                    </text>
                  );
                })}
              </g>
            );
          })}

          {view.open.map((o, i) => {
            const y = rowY(i);
            return (
              <g
                key={`${o.note_path}-${o.line_no ?? "q"}-${i}`}
                className="mt-map__node mt-map__node--open"
                onClick={() => tick(o)}
              >
                <title>{o.kind === "Action" ? "Click to mark done" : `Open "${o.note_title}"`}</title>
                <rect x={RIGHT_X} y={y - 26} width={COL_W} height={52} rx={8} />
                <text x={RIGHT_X + 12} y={y - 8} dominantBaseline="central">
                  {cut(openLabel(o), 30)}
                </text>
                <text x={RIGHT_X + 12} y={y + 12} dominantBaseline="central" className="mt-map__muted">
                  {o.overdue_days != null ? `${o.overdue_days} d overdue · ` : ""}
                  {cut(o.note_title, 24)}
                </text>
              </g>
            );
          })}
        </svg>
      )}

      {view !== null && (view.more_meetings > 0 || view.more_open > 0) && (
        <div className="mt-map__more">
          {view.more_meetings > 0 && (
            <button className="mt-map__link" title="Text match" onClick={() => onSearchMeetings(view.center.name)}>
              +{view.more_meetings} more meetings
            </button>
          )}
          {view.more_open > 0 && (
            <button className="mt-map__link" onClick={onOpenCommitments}>
              +{view.more_open} more open
            </button>
          )}
        </div>
      )}
    </main>
  );
}
