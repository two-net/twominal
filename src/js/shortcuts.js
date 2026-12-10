// Shortcuts (SET-05, USA-02): naming a key press as the menu does, and finding the menu item a
// key press is the shortcut of. The page reads ⌃ and ⌥ shortcuts itself, since the menu never
// hears keys the page leaves alone; the Settings window records new shortcuts with the same names.
//
// Off the Mac, shortcuts are written out, `Ctrl+Shift+T`, and ⌘ (the Windows or Super key)
// is the system's.
//
// Interface: acceleratorFromEvent, chordName, commandKey, menuKey, modifierGlyphs.

import { MAC } from "./ipc.js";

// The keys a shortcut can use, by `KeyboardEvent.code`: their names in an accelerator, which the
// backend reads, and their glyphs, as the menu shows them. A code names the key where it is, so
// ⌥ and ⇧ don't change what was pressed.
const NAMED_KEYS = {
  Comma: ["Comma", ","],
  Period: ["Period", "."],
  Slash: ["Slash", "/"],
  Backslash: ["Backslash", "\\"],
  Semicolon: ["Semicolon", ";"],
  Quote: ["Quote", "'"],
  Backquote: ["Backquote", "`"],
  BracketLeft: ["BracketLeft", "["],
  BracketRight: ["BracketRight", "]"],
  Minus: ["Minus", "-"],
  Equal: ["Equal", "="],
  Enter: ["Enter", "↩"],
  Tab: ["Tab", "⇥"],
  Space: ["Space", "Space"],
  Backspace: ["Backspace", "⌫"],
  Delete: ["Delete", "⌦"],
  Escape: ["Escape", "⎋"],
  ArrowUp: ["Up", "↑"],
  ArrowDown: ["Down", "↓"],
  ArrowLeft: ["Left", "←"],
  ArrowRight: ["Right", "→"],
  Home: ["Home", "↖"],
  End: ["End", "↘"],
  PageUp: ["PageUp", "⇞"],
  PageDown: ["PageDown", "⇟"],
};

// Keys whose names off the Mac differ from both their accelerator names and their glyphs.
const PC_NAMES = { Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Escape: "Esc", Home: "Home", End: "End", PageUp: "Page Up", PageDown: "Page Down" };

/** The key a code names, as `[name, glyph]`, or null for a modifier or a key shortcuts can't use. */
function keyOf(code, pc = !MAC) {
  const letter = /^Key([A-Z])$/.exec(code) ?? /^Digit([0-9])$/.exec(code);
  if (letter) return [letter[1], letter[1]];
  const fn = /^F([1-9]|1[0-9]|2[0-4])$/.exec(code);
  if (fn) return [code, code];
  const named = NAMED_KEYS[code];
  if (named && pc && named[0] in PC_NAMES) return [named[0], PC_NAMES[named[0]]];
  return named ?? null;
}

/**
 * The modifiers held, as the menu shows them: glyphs in its order, ⌃⌥⇧⌘, on a Mac; written out
 * elsewhere, `Ctrl+Alt+Shift+`, where ⌘ is the system's.
 */
export function modifierGlyphs(event, pc = !MAC) {
  if (pc) return `${event.ctrlKey ? "Ctrl+" : ""}${event.altKey ? "Alt+" : ""}${event.shiftKey ? "Shift+" : ""}`;
  return `${event.ctrlKey ? "⌃" : ""}${event.altKey ? "⌥" : ""}${event.shiftKey ? "⇧" : ""}${event.metaKey ? "⌘" : ""}`;
}

/** Whether the key held with a click to open a link, ⌘ on a Mac and Ctrl elsewhere, is down. */
export function commandKey(event, pc = !MAC) {
  return pc ? event.ctrlKey && !event.metaKey : event.metaKey;
}

/**
 * The shortcut a key press makes, while recording one: its accelerator as the backend reads it,
 * e.g. `Cmd+Alt+T`, its glyphs, `⌥⌘T`, and whether it can be a shortcut, which takes ⌘, ⌃ or ⌥
 * unless the key is a function key. Null for a modifier alone, or a key shortcuts can't use.
 *
 * @param {{code: string, metaKey: boolean, ctrlKey: boolean, altKey: boolean, shiftKey: boolean}} event
 * @returns {{accelerator: string, display: string, bindable: boolean} | null}
 */
export function acceleratorFromEvent(event, pc = !MAC) {
  const key = keyOf(event.code, pc);
  if (!key) return null;
  const [name, glyph] = key;
  const cmd = event.metaKey && !pc;
  const modifiers = [
    [cmd, "Cmd"],
    [event.ctrlKey, "Ctrl"],
    [event.altKey, "Alt"],
    [event.shiftKey, "Shift"],
  ]
    .filter(([held]) => held)
    .map(([, modifier]) => modifier);
  return {
    accelerator: [...modifiers, name].join("+"),
    display: `${modifierGlyphs(event, pc)}${glyph}`,
    bindable: cmd || event.ctrlKey || event.altKey || /^F\d+$/.test(name),
  };
}

const MODIFIER_NAMES = {
  cmd: "Cmd", command: "Cmd", cmdorctrl: "Cmd", commandorcontrol: "Cmd", super: "Cmd", meta: "Cmd",
  ctrl: "Ctrl", control: "Ctrl",
  alt: "Alt", option: "Alt",
  shift: "Shift",
};

/**
 * An accelerator in one spelling, so two can be compared: `CmdOrCtrl+Shift+KeyT` and
 * `Cmd+Shift+T` are both `Cmd+Shift+T`.
 */
export function chordName(accelerator) {
  const parts = accelerator.split("+").map((part) => part.trim());
  let key = parts.pop() ?? "";
  key = /^(?:Key|Digit)([A-Za-z0-9])$/.exec(key)?.[1] ?? key;
  if (key.length === 1) key = key.toUpperCase();
  key = { ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Return: "Enter", Esc: "Escape" }[key] ?? key;
  const held = new Set(parts.map((part) => MODIFIER_NAMES[part.toLowerCase()] ?? part));
  return [...["Cmd", "Ctrl", "Alt", "Shift"].filter((name) => held.has(name)), key].join("+");
}

/**
 * The menu item whose shortcut a key press is, such as Show Next Tab for ⌃⇥ (USA-02), or null.
 * ⌘ shortcuts reach the menu by themselves. Keys without ⌘ come to the page, and the menu never
 * hears one the page leaves alone, so the page sends the item's id to `menu_key` instead, the
 * user's own shortcuts included.
 *
 * @param {{code: string, metaKey: boolean, ctrlKey: boolean, altKey: boolean, shiftKey: boolean}} event
 * @param {{id: string, accelerator?: string|null, kind?: string}[]} bindings the effective bindings
 */
export function menuKey(event, bindings) {
  if (event.metaKey) return null;
  const pressed = acceleratorFromEvent(event);
  if (!pressed?.bindable) return null;
  const name = chordName(pressed.accelerator);
  const binding = (bindings ?? []).find(
    (binding) => binding.kind !== "key" && binding.accelerator && chordName(binding.accelerator) === name,
  );
  return binding?.id ?? null;
}
