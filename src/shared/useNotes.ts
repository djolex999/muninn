import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { commands, events, type NoteList_Serialize, type NoteMoved } from "../bindings";
import { useEvent } from "../notepad/hooks";

export const NOTES_KEY = "notes";

/** The notes list, newest first. A blank query lists everything. */
export function useNotes(query: string) {
  const q = query.trim();
  return useQuery({
    queryKey: [NOTES_KEY, q],
    queryFn: () => commands.listNotes(q === "" ? null : q),
  });
}

const FILE_NAME = /[^\\/]+$/;

/** `path`, or where its note is now if that is the one that moved (notes share one folder). */
export function followMove(path: string, moved: NoteMoved): string {
  const [name, old, now] = [path, moved.old, moved.new].map((p) => FILE_NAME.exec(p)?.[0]);
  return name !== undefined && name === old && now !== undefined ? path.replace(FILE_NAME, () => now) : path;
}

/**
 * A note appears when the pipeline finishes: refresh every notes list then. A note that got a new
 * file name keeps its place in the lists; `onMoved` runs with them, so a selected note stays selected.
 */
export function useRefreshNotesOnDone(onMoved?: (moved: NoteMoved) => void): void {
  const client = useQueryClient();
  useEvent(events.noteMoved, (moved) => {
    client.setQueriesData<NoteList_Serialize>({ queryKey: [NOTES_KEY] }, (list) =>
      list && { ...list, items: list.items.map((i) => ({ ...i, path: followMove(i.path, moved) })) },
    );
    onMoved?.(moved);
    void client.invalidateQueries({ queryKey: [NOTES_KEY] });
  });
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void events.pipelineUpdate
      .listen((e) => {
        if (e.payload.stage.stage === "Done") {
          void client.invalidateQueries({ queryKey: [NOTES_KEY] });
        }
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [client]);
}
