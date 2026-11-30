/** Recording a global shortcut in the settings field, and showing it as ⌘ ⇧ M. Pure. */

import { IS_WINDOWS } from "../shared/platform";

export interface KeyInput {
  code: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export type Captured =
  | { kind: "cancel" }
  /** A modifier on its own, or a key without a modifier: keep waiting. */
  | { kind: "wait" }
  | { kind: "shortcut"; value: string };

const MODIFIER_CODES = new Set([
  "MetaLeft",
  "MetaRight",
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "CapsLock",
  "Fn",
]);

/** The plugin parses DOM key names (`KeyM`, `Digit1`, `ArrowUp`, `F5`) and single letters. */
function keyName(code: string): string {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  return code;
}

/**
 * Turns a keydown into the shortcut string the Rust side registers (`Cmd+Shift+M`). Escape
 * cancels; at least one modifier is required (a bare letter would steal typing everywhere).
 */
export function captureShortcut(e: KeyInput): Captured {
  if (e.code === "Escape") return { kind: "cancel" };
  if (MODIFIER_CODES.has(e.code)) return { kind: "wait" };
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push(IS_WINDOWS ? "Super" : "Cmd");
  if (mods.length === 0) return { kind: "wait" };
  return { kind: "shortcut", value: [...mods, keyName(e.code)].join("+") };
}

const GLYPHS: Record<string, string> = {
  cmd: "⌘",
  command: "⌘",
  super: "⌘",
  cmdorctrl: "⌘",
  cmdorcontrol: "⌘",
  commandorctrl: "⌘",
  commandorcontrol: "⌘",
  ctrl: "⌃",
  control: "⌃",
  alt: "⌥",
  option: "⌥",
  shift: "⇧",
  arrowup: "↑",
  arrowdown: "↓",
  arrowleft: "←",
  arrowright: "→",
  space: "Space",
  enter: "↩",
  tab: "⇥",
  backspace: "⌫",
  minus: "-",
  equal: "=",
  comma: ",",
  period: ".",
  slash: "/",
  semicolon: ";",
  quote: "'",
  backquote: "`",
  backslash: "\\",
  bracketleft: "[",
  bracketright: "]",
};

/** `Cmd+Shift+M` becomes `⌘ ⇧ M` (`Ctrl+Shift+M` on Windows). Unknown parts are shown as they are. */
export function shortcutGlyphs(shortcut: string): string {
  return shortcut
    .split("+")
    .map((part) => {
      const trimmed = part.trim();
      const lower = trimmed.toLowerCase();
      const known = (IS_WINDOWS ? WINDOWS_NAMES[lower] : undefined) ?? GLYPHS[lower];
      if (known !== undefined) return known;
      if (/^key[a-z]$/.test(lower)) return trimmed.slice(3).toUpperCase();
      if (/^digit[0-9]$/.test(lower)) return trimmed.slice(5);
      return trimmed.length === 1 ? trimmed.toUpperCase() : trimmed;
    })
    .join(IS_WINDOWS ? "+" : " ");
}

/** Windows wording for the same names: Ctrl, Alt, Shift and Win are written out, no symbols. */
const WINDOWS_NAMES: Record<string, string> = {
  cmd: "Win",
  command: "Win",
  super: "Win",
  cmdorctrl: "Ctrl",
  cmdorcontrol: "Ctrl",
  commandorctrl: "Ctrl",
  commandorcontrol: "Ctrl",
  ctrl: "Ctrl",
  control: "Ctrl",
  alt: "Alt",
  option: "Alt",
  shift: "Shift",
  enter: "Enter",
  tab: "Tab",
  backspace: "Backspace",
};
