import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type GraphNode_Serialize, type MapOpenItem } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { INDEX_KEY } from "../shared/useIndex";

interface Props {
  node: GraphNode_Serialize;
  /** The notes this node came up in (its own note for a meeting). */
  paths: string[];
  /** Every other person, company, project and topic, for "Same as…". */
  others: GraphNode_Serialize[];
  onOpenNote: (path: string) => void;
  onMerged: (intoId: string) => void;
}

/** What was decided and what is still open around one node, and merging a double into it. */
export function NodeDetails({ node, paths, others, onOpenNote, onMerged }: Props) {
  const client = useQueryClient();
  const refresh = () => client.invalidateQueries({ queryKey: [INDEX_KEY] });
  const detail = useQuery({
    queryKey: [INDEX_KEY, "map", "detail", ...paths],
    queryFn: () => commands.mapNodeDetail(paths),
  });
  const tick = useMutation({
    mutationFn: (o: MapOpenItem) => commands.tickCommitment(o.note_path, o.line_no ?? 0, o.action_text ?? "", true),
    onSettled: refresh,
  });
  const merge = useMutation({
    mutationFn: (into: string) => commands.mapMerge(node.id, node.label, into),
    onSuccess: async (_, into) => {
      await refresh();
      onMerged(into);
    },
  });
  const unmerge = useMutation({ mutationFn: (id: string) => commands.mapUnmerge(id), onSettled: refresh });

  const failed = detail.error ?? tick.error ?? merge.error ?? unmerge.error;
  const d = detail.data ?? null;
  const more = (n: number) => (n > 0 ? <p className="mt-map__muted">+{n} more in the notes</p> : null);

  return (
    <>
      {failed && <p className="mt-map__error">{describeError(failed)}</p>}
      {d !== null && d.open.length > 0 && (
        <section className="mt-graph__group">
          <h3 className="mt-graph__group-title">Still open</h3>
          {d.open.map((o) => {
            const tickable = o.kind === "Action" && o.line_no != null && o.action_text != null;
            return (
              <button
                key={`${o.note_path}|${o.line_no ?? ""}|${o.text}`}
                className="mt-graph__line"
                title={tickable ? `Mark done (${o.note_title})` : `Open ${o.note_title}`}
                onClick={() => (tickable ? tick.mutate(o) : onOpenNote(o.note_path))}
              >
                <span aria-hidden="true">{tickable ? "○" : "?"}</span>
                <span>{o.text}</span>
              </button>
            );
          })}
          {more(d.more_open)}
        </section>
      )}
      {d !== null && d.decisions.length > 0 && (
        <section className="mt-graph__group">
          <h3 className="mt-graph__group-title">Decided</h3>
          {d.decisions.map((x) => (
            <button key={`${x.note_path}|${x.text}`} className="mt-graph__line" title={`Open ${x.note_title}`} onClick={() => onOpenNote(x.note_path)}>
              {x.text}
            </button>
          ))}
          {more(d.more_decisions)}
        </section>
      )}
      {node.kind !== "Meeting" && (
        <section className="mt-graph__group">
          {node.merged.map((m) => (
            <p key={m.id} className="mt-map__muted">
              Includes “{m.label}”{" "}
              <button className="mt-map__link" onClick={() => unmerge.mutate(m.id)}>
                Undo
              </button>
            </p>
          ))}
          <select
            className="mt-graph__merge"
            aria-label={`Merge ${node.label} into another name`}
            value=""
            disabled={merge.isPending}
            onChange={(e) => e.target.value !== "" && merge.mutate(e.target.value)}
          >
            <option value="">Same as…</option>
            {[...others]
              .sort((a, b) => a.label.localeCompare(b.label))
              .map((o) => (
                <option key={o.id} value={o.id}>
                  {o.label} ({o.kind.toLowerCase()})
                </option>
              ))}
          </select>
        </section>
      )}
    </>
  );
}
