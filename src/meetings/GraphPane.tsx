import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type WheelEvent } from "react";
import { commands, events, type GraphNode_Serialize, type NodeKind } from "../bindings";
import { NodeDetails } from "./NodeDetails";
import { useEvent } from "../notepad/hooks";
import { describeError } from "../popover/useRecorder";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";

interface Props {
  onOpenNote: (path: string) => void;
  /** The focused person view (the older map) for one person. */
  onFocusPerson: (name: string) => void;
}

const SINGULAR: Record<NodeKind, string> = {
  Meeting: "Meeting",
  Person: "Person",
  Company: "Company",
  Project: "Project",
  Topic: "Topic",
};

const KINDS: { kind: NodeKind; label: string }[] = [
  { kind: "Meeting", label: "Meetings" },
  { kind: "Person", label: "People" },
  { kind: "Company", label: "Companies" },
  { kind: "Project", label: "Projects" },
  { kind: "Topic", label: "Topics" },
];

/** A node in the simulation: position and speed live here, between renders. */
interface SimNode {
  id: string;
  x: number;
  y: number;
  vx: number;
  vy: number;
  /** Pinned while dragged. */
  fixed: boolean;
}

const SPRING = 80;
const REPEL = 2200;
const GRAVITY = 0.012;
const DAMPING = 0.82;
const ALPHA_MIN = 0.015;
const PAN_STEP = 60;

/** Where every dot was, kept while the app runs: coming back to the map does not reshuffle it. */
const POSITIONS = new Map<string, { x: number; y: number }>();

function radius(n: GraphNode_Serialize): number {
  return n.kind === "Meeting" ? 7 : 5 + 3 * Math.sqrt(n.weight);
}

function cut(s: string, max: number): string {
  return s.length <= max ? s : `${s.slice(0, max - 1)}…`;
}

function shortDate(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

/** One step of a small force layout: nodes push apart, links pull together, all drift to 0,0. */
function step(nodes: SimNode[], links: [number, number][], alpha: number) {
  for (let i = 0; i < nodes.length; i++) {
    const a = nodes[i];
    if (a === undefined) continue;
    for (let j = i + 1; j < nodes.length; j++) {
      const b = nodes[j];
      if (b === undefined) continue;
      let dx = a.x - b.x;
      let dy = a.y - b.y;
      let d2 = dx * dx + dy * dy;
      if (d2 < 1) {
        dx = Math.random() - 0.5;
        dy = Math.random() - 0.5;
        d2 = 1;
      }
      if (d2 > 250_000) continue;
      const f = (REPEL * alpha) / d2;
      const d = Math.sqrt(d2);
      a.vx += (dx / d) * f;
      a.vy += (dy / d) * f;
      b.vx -= (dx / d) * f;
      b.vy -= (dy / d) * f;
    }
  }
  for (const [s, t] of links) {
    const a = nodes[s];
    const b = nodes[t];
    if (a === undefined || b === undefined) continue;
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const d = Math.sqrt(dx * dx + dy * dy) || 1;
    const f = ((d - SPRING) / d) * 0.06 * alpha;
    a.vx += dx * f;
    a.vy += dy * f;
    b.vx -= dx * f;
    b.vy -= dy * f;
  }
  for (const n of nodes) {
    if (n.fixed) {
      n.vx = 0;
      n.vy = 0;
      continue;
    }
    n.vx = (n.vx - n.x * GRAVITY * alpha) * DAMPING;
    n.vy = (n.vy - n.y * GRAVITY * alpha) * DAMPING;
    n.x += n.vx;
    n.y += n.vy;
  }
}

function linksFor(nodes: SimNode[], edges: [string, string][]): [number, number][] {
  const index = new Map(nodes.map((n, i) => [n.id, i]));
  const links: [number, number][] = [];
  for (const [s, t] of edges) {
    const a = index.get(s);
    const b = index.get(t);
    if (a !== undefined && b !== undefined) links.push([a, b]);
  }
  return links;
}

/**
 * The whole map (2026-11-26): every note and every person, company, project and topic Huginn
 * found in them, as one graph to explore. Drag to move, scroll to zoom, click to see what links
 * to what. Built from the index; Huginn reads new notes every 10 minutes.
 */
export function GraphPane({ onOpenNote, onFocusPerson }: Props) {
  const client = useQueryClient();
  const indexError = useIndexRefresh();
  const graph = useQuery({ queryKey: [INDEX_KEY, "map", "graph"], queryFn: () => commands.mapGraph() });
  useEvent(events.mapUpdated, () => void client.invalidateQueries({ queryKey: [INDEX_KEY, "map", "graph"] }));
  const readNow = useMutation({
    mutationFn: () => commands.mapReadNow(),
    onSettled: () => client.invalidateQueries({ queryKey: [INDEX_KEY] }),
  });

  const [hidden, setHidden] = useState<Set<NodeKind>>(() => new Set());
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [oneOffs, setOneOffs] = useState(false);
  const [hover, setHover] = useState<string | null>(null);
  const [view, setView] = useState({ x: 0, y: 0, k: 1 });
  const [, setFrame] = useState(0);
  const sim = useRef<Map<string, SimNode>>(new Map());
  const alpha = useRef(1);
  const raf = useRef<number | null>(null);
  const svg = useRef<SVGSVGElement>(null);
  const drag = useRef<{ mode: "pan" | "node"; id?: string; sx: number; sy: number; moved: boolean; vx: number; vy: number } | null>(null);

  const data = graph.data ?? null;
  // The running animation reads the current edges from here, not from the render that started it.
  const edgesRef = useRef<[string, string][]>([]);

  const q = query.trim().toLowerCase();

  // What is shown: the hidden kinds filtered out, edges only between shown nodes. A thing that
  // came up in one meeting stays off the map until it is searched for or its meeting is selected.
  const shown = useMemo(() => {
    if (data === null) return { nodes: [] as GraphNode_Serialize[], edges: [] as [string, string][] };
    const near = new Set<string>();
    if (selected !== null) {
      near.add(selected);
      for (const e of data.edges) {
        if (e.source === selected) near.add(e.target);
        if (e.target === selected) near.add(e.source);
      }
    }
    const nodes = data.nodes.filter(
      (n) =>
        !hidden.has(n.kind) &&
        (oneOffs || n.kind === "Meeting" || n.weight > 1 || n.merged.length > 0 || near.has(n.id) || (q !== "" && n.label.toLowerCase().includes(q))),
    );
    const ids = new Set(nodes.map((n) => n.id));
    const edges = data.edges.filter((e) => ids.has(e.source) && ids.has(e.target)).map((e) => [e.source, e.target] as [string, string]);
    return { nodes, edges };
  }, [data, hidden, oneOffs, selected, q]);

  edgesRef.current = shown.edges;

  const neighbors = useMemo(() => {
    const m = new Map<string, Set<string>>();
    for (const [s, t] of shown.edges) {
      if (!m.has(s)) m.set(s, new Set());
      if (!m.has(t)) m.set(t, new Set());
      m.get(s)?.add(t);
      m.get(t)?.add(s);
    }
    return m;
  }, [shown]);

  const byId = useMemo(() => new Map((data?.nodes ?? []).map((n) => [n.id, n])), [data]);

  // Keep known positions; a new node starts next to a node it links to, or near the middle.
  useEffect(() => {
    const next = new Map<string, SimNode>();
    let added = 0;
    let restored = 0;
    for (const n of shown.nodes) {
      const old = sim.current.get(n.id);
      if (old) {
        next.set(n.id, old);
        continue;
      }
      const kept = POSITIONS.get(n.id);
      if (kept) {
        restored += 1;
        next.set(n.id, { id: n.id, ...kept, vx: 0, vy: 0, fixed: false });
        continue;
      }
      added += 1;
      const near = [...(neighbors.get(n.id) ?? [])].map((id) => next.get(id) ?? sim.current.get(id) ?? POSITIONS.get(id)).find((p) => p !== undefined);
      const angle = Math.random() * Math.PI * 2;
      const r = near ? 30 : 150 + Math.random() * 150;
      next.set(n.id, {
        id: n.id,
        x: (near?.x ?? 0) + Math.cos(angle) * r,
        y: (near?.y ?? 0) + Math.sin(angle) * r,
        vx: 0,
        vy: 0,
        fixed: false,
      });
    }
    const first = sim.current.size === 0;
    sim.current = next;
    if (first && added > 0 && restored === 0) {
      // Lay a new map out before it is drawn, so it opens settled instead of flying apart.
      const nodes = [...next.values()];
      const links = linksFor(nodes, edgesRef.current);
      for (let a = 1; a > ALPHA_MIN; a *= 0.985) step(nodes, links, a);
      for (const n of nodes) POSITIONS.set(n.id, { x: n.x, y: n.y });
      alpha.current = ALPHA_MIN;
    } else if (first) {
      // Coming back: the kept dots stay where they were; only new ones need to find a place.
      alpha.current = added > 0 ? 0.3 : ALPHA_MIN;
    } else if (added > 0) {
      alpha.current = Math.max(alpha.current, 0.3);
    }
    kick();
  }, [shown, neighbors]);

  const kick = () => {
    if (raf.current !== null) return;
    const loop = () => {
      const nodes = [...sim.current.values()];
      const links = linksFor(nodes, edgesRef.current);
      step(nodes, links, alpha.current);
      alpha.current *= 0.985;
      for (const n of nodes) POSITIONS.set(n.id, { x: n.x, y: n.y });
      setFrame((f) => f + 1);
      if (alpha.current > ALPHA_MIN || drag.current?.mode === "node") {
        raf.current = requestAnimationFrame(loop);
      } else {
        raf.current = null;
      }
    };
    raf.current = requestAnimationFrame(loop);
  };

  useEffect(
    () => () => {
      if (raf.current !== null) cancelAnimationFrame(raf.current);
      // StrictMode remounts: a stale id here would make `kick` think a loop still runs.
      raf.current = null;
    },
    [],
  );

  // Start centered in the pane.
  useEffect(() => {
    const el = svg.current;
    if (el === null) return;
    const r = el.getBoundingClientRect();
    setView((v) => (v.x === 0 && v.y === 0 ? { x: r.width / 2, y: r.height / 2, k: 1 } : v));
  }, [data !== null]);

  const toWorld = (clientX: number, clientY: number) => {
    const r = svg.current?.getBoundingClientRect();
    return { x: (clientX - (r?.left ?? 0) - view.x) / view.k, y: (clientY - (r?.top ?? 0) - view.y) / view.k };
  };

  const onWheel = (e: WheelEvent<SVGSVGElement>) => {
    const r = svg.current?.getBoundingClientRect();
    const mx = e.clientX - (r?.left ?? 0);
    const my = e.clientY - (r?.top ?? 0);
    const k = Math.min(4, Math.max(0.2, view.k * Math.exp(-e.deltaY * 0.0015)));
    setView({ k, x: mx - ((mx - view.x) / view.k) * k, y: my - ((my - view.y) / view.k) * k });
  };

  const onPointerDown = (e: ReactPointerEvent<SVGSVGElement>, id?: string) => {
    e.stopPropagation();
    (e.target as Element).setPointerCapture?.(e.pointerId);
    drag.current = { mode: id ? "node" : "pan", id, sx: e.clientX, sy: e.clientY, moved: false, vx: view.x, vy: view.y };
    if (id) {
      const n = sim.current.get(id);
      if (n) n.fixed = true;
      alpha.current = Math.max(alpha.current, 0.3);
      kick();
    }
  };

  const onPointerMove = (e: ReactPointerEvent<SVGSVGElement>) => {
    const d = drag.current;
    if (d === null) return;
    if (Math.abs(e.clientX - d.sx) + Math.abs(e.clientY - d.sy) > 3) d.moved = true;
    if (d.mode === "pan") {
      setView((v) => ({ ...v, x: d.vx + e.clientX - d.sx, y: d.vy + e.clientY - d.sy }));
    } else if (d.id) {
      const n = sim.current.get(d.id);
      if (n) {
        const p = toWorld(e.clientX, e.clientY);
        n.x = p.x;
        n.y = p.y;
      }
    }
  };

  const onPointerUp = () => {
    const d = drag.current;
    drag.current = null;
    if (d === null) return;
    if (d.mode === "node" && d.id) {
      const n = sim.current.get(d.id);
      if (n) n.fixed = false;
      if (!d.moved) setSelected((s) => (s === d.id ? null : (d.id ?? null)));
    } else if (!d.moved) {
      setSelected(null);
    }
  };

  /** Moves the view so this node sits in the middle. */
  const centerOn = (id: string) => {
    const n = sim.current.get(id);
    const r = svg.current?.getBoundingClientRect();
    if (!n || !r) return;
    setView((v) => ({ ...v, x: r.width / 2 - n.x * v.k, y: r.height / 2 - n.y * v.k }));
  };

  const select = (id: string) => {
    setSelected(id);
    centerOn(id);
  };

  const onNodeKey = (e: KeyboardEvent<SVGGElement>, n: GraphNode_Serialize) => {
    if (e.key === "Enter" && n.id === selected && n.path != null) onOpenNote(n.path);
    else if (e.key === "Enter" || e.key === " ") select(n.id);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  const onMapKey = (e: KeyboardEvent<SVGSVGElement>) => {
    const pan: Record<string, [number, number]> = {
      ArrowLeft: [PAN_STEP, 0],
      ArrowRight: [-PAN_STEP, 0],
      ArrowUp: [0, PAN_STEP],
      ArrowDown: [0, -PAN_STEP],
    };
    const by = pan[e.key];
    if (by) setView((v) => ({ ...v, x: v.x + by[0], y: v.y + by[1] }));
    else if (e.key === "+" || e.key === "=" || e.key === "-") {
      const r = svg.current?.getBoundingClientRect();
      const mx = (r?.width ?? 0) / 2;
      const my = (r?.height ?? 0) / 2;
      setView((v) => {
        const k = Math.min(4, Math.max(0.2, v.k * (e.key === "-" ? 0.8 : 1.25)));
        return { k, x: mx - ((mx - v.x) / v.k) * k, y: my - ((my - v.y) / v.k) * k };
      });
    } else if (e.key === "Escape") setSelected(null);
    else return;
    e.preventDefault();
  };

  const matches = useMemo(
    () => (q === "" ? [] : shown.nodes.filter((n) => n.label.toLowerCase().includes(q)).sort((a, b) => b.weight - a.weight)),
    [q, shown],
  );
  const matchIds = useMemo(() => new Set(matches.map((n) => n.id)), [matches]);

  const focus = hover ?? selected;
  const lit = focus === null ? null : new Set([focus, ...(neighbors.get(focus) ?? [])]);
  const sel = selected === null ? null : (byId.get(selected) ?? null);
  const selNeighbors = selected === null ? [] : [...(neighbors.get(selected) ?? [])].map((id) => byId.get(id)).filter((n) => n !== undefined);

  const oneOffCount = useMemo(
    () => (data?.nodes ?? []).filter((n) => n.kind !== "Meeting" && n.weight === 1 && n.merged.length === 0).length,
    [data],
  );

  const counts = useMemo(() => {
    const c = new Map<NodeKind, number>();
    for (const n of data?.nodes ?? []) c.set(n.kind, (c.get(n.kind) ?? 0) + 1);
    return c;
  }, [data]);

  const toggleKind = (k: NodeKind) =>
    setHidden((prev) => {
      const next = new Set(prev);
      if (next.has(k)) next.delete(k);
      else next.add(k);
      return next;
    });

  const error =
    indexError ??
    (graph.error ? describeError(graph.error) : null) ??
    (readNow.error ? describeError(readNow.error) : null);

  const showLabel = (n: GraphNode_Serialize) =>
    view.k > 1.3 || n.weight >= 3 || (n.kind !== "Meeting" && shown.nodes.length <= 80) || (lit?.has(n.id) ?? false) || matchIds.has(n.id) || n.kind === "Project" || n.kind === "Company";

  return (
    <main className="mt-graph">
      <header className="mt-graph__head">
        <h1 className="mt-map__title">Map</h1>
        <input
          className="mt-map__search"
          type="search"
          placeholder="Find a person, company, topic…"
          aria-label="Find on the map"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            const first = matches[0];
            if (e.key === "Enter" && first !== undefined) select(first.id);
          }}
        />
      </header>

      <div className="mt-graph__bar">
        {KINDS.map(({ kind, label }) => (
          <button
            key={kind}
            className={`mt-graph__chip mt-graph__chip--${kind.toLowerCase()}`}
            aria-pressed={!hidden.has(kind)}
            onClick={() => toggleKind(kind)}
          >
            <span className="mt-graph__dot" aria-hidden="true" />
            {label} <span className="mt-map__muted">{counts.get(kind) ?? 0}</span>
          </button>
        ))}
        {oneOffCount > 0 && (
          <button className="mt-graph__chip" aria-pressed={oneOffs} onClick={() => setOneOffs((v) => !v)}>
            One-offs <span className="mt-map__muted">{oneOffCount}</span>
          </button>
        )}
        <span className="mt-graph__status">
          {data !== null && data.unread > 0 ? `Huginn still has ${data.unread} note${data.unread === 1 ? "" : "s"} to read` : ""}
        </span>
        <button className="mt-map__link" disabled={readNow.isPending} onClick={() => readNow.mutate()}>
          {readNow.isPending ? "Reading…" : "Read new notes now"}
        </button>
      </div>

      {error !== null && <p className="mt-map__error">{error}</p>}

      <div className="mt-graph__stage">
        {data !== null && data.nodes.length === 0 && (
          <p className="mt-map__empty mt-graph__empty">No notes in the index yet.</p>
        )}
        <svg
          ref={svg}
          className="mt-graph__svg"
          onWheel={onWheel}
          onPointerDown={(e) => onPointerDown(e)}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerLeave={onPointerUp}
          role="group"
          tabIndex={0}
          onKeyDown={onMapKey}
          aria-label="Map of meetings, people, companies, projects and topics. Arrows move, plus and minus zoom."
        >
          <g transform={`translate(${view.x},${view.y}) scale(${view.k})`}>
            {shown.edges.map(([s, t]) => {
              const a = sim.current.get(s);
              const b = sim.current.get(t);
              if (!a || !b) return null;
              const on = lit !== null && lit.has(s) && lit.has(t) && (s === focus || t === focus);
              return (
                <line
                  key={`${s}|${t}`}
                  className={`mt-graph__edge${on ? " mt-graph__edge--on" : ""}${lit !== null && !on ? " mt-graph__dim" : ""}`}
                  x1={a.x}
                  y1={a.y}
                  x2={b.x}
                  y2={b.y}
                />
              );
            })}
            {shown.nodes.map((n) => {
              const p = sim.current.get(n.id);
              if (!p) return null;
              const r = radius(n);
              const dim = lit !== null && !lit.has(n.id);
              return (
                <g
                  key={n.id}
                  className={`mt-graph__node mt-graph__node--${n.kind.toLowerCase()}${dim ? " mt-graph__dim" : ""}${n.id === selected ? " mt-graph__node--sel" : ""}${matchIds.has(n.id) ? " mt-graph__node--match" : ""}`}
                  transform={`translate(${p.x},${p.y})`}
                  role="button"
                  tabIndex={0}
                  aria-label={`${SINGULAR[n.kind]}: ${n.label}`}
                  aria-pressed={n.id === selected}
                  onKeyDown={(e) => onNodeKey(e, n)}
                  onFocus={() => setHover(n.id)}
                  onBlur={() => setHover((h) => (h === n.id ? null : h))}
                  onPointerDown={(e) => onPointerDown(e as unknown as ReactPointerEvent<SVGSVGElement>, n.id)}
                  onPointerEnter={() => setHover(n.id)}
                  onPointerLeave={() => setHover((h) => (h === n.id ? null : h))}
                  onDoubleClick={() => {
                    if (n.kind === "Meeting" && n.path != null) onOpenNote(n.path);
                  }}
                >
                  {n.kind === "Meeting" ? (
                    <rect x={-r} y={-r} width={r * 2} height={r * 2} rx={2.5} />
                  ) : (
                    <circle r={r} />
                  )}
                  {showLabel(n) && (
                    <text y={r + 11} textAnchor="middle" fontSize={11 / Math.max(view.k, 0.8)}>
                      {cut(n.label, 26)}
                    </text>
                  )}
                </g>
              );
            })}
          </g>
        </svg>

        {sel !== null && (
          <aside className="mt-graph__panel">
            <span className={`mt-graph__kind mt-graph__chip--${sel.kind.toLowerCase()}`}>
              <span className="mt-graph__dot" aria-hidden="true" />
              {SINGULAR[sel.kind]}
            </span>
            <h2 className="mt-graph__name">{sel.label}</h2>
            <p className="mt-map__muted">
              {sel.kind === "Meeting"
                ? shortDate(sel.date_iso)
                : `${sel.weight} meeting${sel.weight === 1 ? "" : "s"} · last ${shortDate(sel.date_iso)}`}
            </p>
            <div className="mt-graph__actions">
              {sel.kind === "Meeting" && sel.path != null && (
                <button className="mt-graph__btn" onClick={() => onOpenNote(sel.path ?? "")}>
                  Open note
                </button>
              )}
              {sel.kind === "Person" && (
                <button className="mt-graph__btn" onClick={() => onFocusPerson(sel.label)}>
                  Meetings and open items
                </button>
              )}
              <button className="mt-graph__btn mt-graph__btn--ghost" onClick={() => setSelected(null)}>
                Close
              </button>
            </div>
            <NodeDetails
              key={sel.id}
              node={sel}
              // From all edges: hiding the Meetings chip must not empty the panel.
              paths={
                sel.path != null
                  ? [sel.path]
                  : (data?.edges ?? []).flatMap((e) => {
                      const path = e.target === sel.id ? byId.get(e.source)?.path : null;
                      return path != null ? [path] : [];
                    })
              }
              others={data?.nodes.filter((n) => n.kind !== "Meeting" && n.id !== sel.id) ?? []}
              onOpenNote={onOpenNote}
              onMerged={(into) => setSelected(into)}
            />
            {KINDS.map(({ kind, label }) => {
              const list = selNeighbors
                .filter((n) => n.kind === kind)
                .sort((a, b) => (kind === "Meeting" ? b.date_iso.localeCompare(a.date_iso) : b.weight - a.weight));
              if (list.length === 0) return null;
              return (
                <section key={kind} className="mt-graph__group">
                  <h3 className="mt-graph__group-title">{label}</h3>
                  {list.map((n) => (
                    <button key={n.id} className="mt-graph__item" onClick={() => select(n.id)}>
                      <span className={`mt-graph__dot mt-graph__chip--${n.kind.toLowerCase()}`} aria-hidden="true" />
                      <span className="mt-graph__item-label">{n.label}</span>
                      <span className="mt-map__muted">{n.kind === "Meeting" ? shortDate(n.date_iso) : n.weight}</span>
                    </button>
                  ))}
                </section>
              );
            })}
          </aside>
        )}
      </div>
      <p className="mt-map__muted mt-graph__hint">
        Drag to move, scroll to zoom, click a dot to see what it links to and what is still open, double-click a meeting to open it. Huginn reads new notes every 10 minutes.
      </p>
    </main>
  );
}
