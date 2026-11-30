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

/**
 * Synchronous OS check for wording and key handling, where waiting for `app_platform` would flash the
 * macOS text first. WebView2 reports "Windows NT" in its user agent; everything else keeps macOS text.
 */
export const IS_WINDOWS: boolean = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

/** `macOr("Trash", "Recycle Bin")`: the macOS text is returned unchanged on macOS. */
export function macOr<T>(mac: T, win: T): T {
  return IS_WINDOWS ? win : mac;
}

/** The modifier of in-app shortcuts: Cmd on macOS, Ctrl on Windows. */
export function hasModKey(e: { metaKey: boolean; ctrlKey: boolean }): boolean {
  return IS_WINDOWS ? e.ctrlKey : e.metaKey;
}

/** How the modifier reads in hint text: ⌘ or Ctrl+. */
export const MOD_LABEL: string = macOr("⌘", "Ctrl+");

/** "this Mac" on macOS, "this computer" on Windows. */
export const THIS_COMPUTER: string = macOr("this Mac", "this computer");
