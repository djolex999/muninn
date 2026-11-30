import { useQuery } from "@tanstack/react-query";
import { commands, type AppPlatform } from "../bindings";

let cached: Promise<AppPlatform> | undefined;

/** The OS the app runs on. Asked of Rust once; a failed ask is retried next time. */
export function getPlatform(): Promise<AppPlatform> {
  cached ??= commands.appPlatform().catch((e: unknown) => {
    cached = undefined;
    throw e;
  });
  return cached;
}

export async function isWindows(): Promise<boolean> {
  return (await getPlatform()) === "windows";
}

/** For components: `undefined` until Rust has answered (a few milliseconds). */
export function usePlatform(): AppPlatform | undefined {
  return useQuery({ queryKey: ["app-platform"], queryFn: getPlatform, staleTime: Infinity }).data;
}
