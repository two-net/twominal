// Shortcuts (SET-05, USA-02): naming a key press as the menu does, and finding the menu item a
// key press is the shortcut of. The page reads ⌃ and ⌥ shortcuts itself, since the menu never
// hears keys the page leaves alone; the Settings window records new shortcuts with the same names.
//
// Interface: acceleratorFromEvent, chordName, menuKey, modifierGlyphs.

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

/** The key a code names, as `[name, glyph]`, or null for a modifier or a key shortcuts can't use. */
function keyOf(code) {
  const letter = /^Key([A-Z])$/.exec(code) ?? /^Digit([0-9])$/.exec(code);
  if (letter) return [letter[1], letter[1]];
  const fn = /^F([1-9]|1[0-9]|2[0-4])$/.exec(code);
  if (fn) return [code, code];
  return NAMED_KEYS[code] ?? null;
}

/** The modifiers held, as glyphs in the menu's order: ⌃⌥⇧⌘. */
export function modifierGlyphs(event) {
  return `${event.ctrlKey ? "⌃" : ""}${event.altKey ? "⌥" : ""}${event.shiftKey ? "⇧" : ""}${event.metaKey ? "⌘" : ""}`;
}

/**
 * The shortcut a key press makes, while recording one: its accelerator as the backend reads it,
 * e.g. `Cmd+Alt+T`, its glyphs, `⌥⌘T`, and whether it can be a shortcut, which takes ⌘, ⌃ or ⌥
 * unless the key is a function key. Null for a modifier alone, or a key shortcuts can't use.
 *
 * @param {{code: string, metaKey: boolean, ctrlKey: boolean, altKey: boolean, shiftKey: boolean}} event
 * @returns {{accelerator: string, display: string, bindable: boolean} | null}
 */
export function acceleratorFromEvent(event) {
  const key = keyOf(event.code);
  if (!key) return null;
  const [name, glyph] = key;
  const modifiers = [
    [event.metaKey, "Cmd"],
    [event.ctrlKey, "Ctrl"],
    [event.altKey, "Alt"],
    [event.shiftKey, "Shift"],
  ]
    .filter(([held]) => held)
    .map(([, modifier]) => modifier);
  return {
    accelerator: [...modifiers, name].join("+"),
    display: `${modifierGlyphs(event)}${glyph}`,
    bindable: event.metaKey || event.ctrlKey || event.altKey || /^F\d+$/.test(name),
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
