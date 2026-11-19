import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import { commands, type Settings_Serialize } from "../bindings";
import { NOTES_KEY } from "./useNotes";

export const SETTINGS_KEY = ["settings"] as const;

/** Saves run one after another, so two quick edits cannot overwrite each other. */
let queue: Promise<unknown> = Promise.resolve();

/**
 * Settings live in Rust; this is a view. `save` merges a patch into the settings as Rust has
 * them right now (not a cached copy, another window may have changed them) and the value the
 * command returns is the new truth. A rejected save leaves the old settings in place.
 */
export function useSettings() {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: () => commands.getSettings(),
    // Another window may have changed them: always refetch when this one is shown again.
    staleTime: 0,
  });

  const save = useCallback(
    (patch: Partial<Settings_Serialize>): Promise<Settings_Serialize> => {
      const run = async () => {
        const current = await commands.getSettings();
        const saved = await commands.updateSettings({ ...current, ...patch });
        client.setQueryData(SETTINGS_KEY, saved);
        // The notes folder may have changed: the lists and the "folder exists" check re-read it.
        void client.invalidateQueries({ queryKey: [NOTES_KEY] });
        return saved;
      };
      const result = queue.then(run, run);
      queue = result.catch(() => undefined);
      return result;
    },
    [client],
  );

  return { settings: query.data, error: query.error, save };
}
