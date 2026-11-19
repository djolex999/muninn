import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { commands, events } from "../bindings";

export const NOTES_KEY = "notes";

/** The notes list, newest first. A blank query lists everything. */
export function useNotes(query: string) {
  const q = query.trim();
  return useQuery({
    queryKey: [NOTES_KEY, q],
    queryFn: () => commands.listNotes(q === "" ? null : q),
  });
}

/** A note appears when the pipeline finishes: refresh every notes list then. */
export function useRefreshNotesOnDone(): void {
  const client = useQueryClient();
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
