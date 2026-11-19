import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { commands, events } from "../bindings";
import { describeError } from "../popover/useRecorder";

/** Every query that reads the index starts with this key, so one call refreshes them all. */
export const INDEX_KEY = "index";

/**
 * Reads the notes folder into the index when the view opens, when the window gets focus (edits
 * made in Obsidian show up) and when the pipeline writes a note; then refetches the index
 * queries. Returns the last reindex error, or null.
 */
export function useIndexRefresh(): string | null {
  const client = useQueryClient();
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const run = () => {
      commands
        .reindexNotes()
        .then(() => {
          if (cancelled) return;
          setError(null);
          void client.invalidateQueries({ queryKey: [INDEX_KEY] });
        })
        .catch((e: unknown) => {
          if (!cancelled) setError(describeError(e));
        });
    };
    run();
    window.addEventListener("focus", run);

    let unlisten: (() => void) | undefined;
    void events.pipelineUpdate
      .listen((e) => {
        if (e.payload.stage.stage === "Done") run();
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });

    return () => {
      cancelled = true;
      window.removeEventListener("focus", run);
      unlisten?.();
    };
  }, [client]);

  return error;
}
