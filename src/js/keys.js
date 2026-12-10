// Encodes special keys for the terminal. Printable text arrives through the input element
// instead, so keyboard layouts, dead keys and input methods keep working (TERM-12).

const CSI = "\x1b[";
const SS3 = "\x1bO";

// Cursor keys: final byte, sent with SS3 in application cursor mode.
const CURSOR_KEYS = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };
// Keys sent as CSI <n> ~.
const TILDE_KEYS = {
  Insert: 2, Delete: 3, PageUp: 5, PageDown: 6,
  F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24,
};
const SS3_KEYS = { F1: "P", F2: "Q", F3: "R", F4: "S" };
// Keypad keys: their numbers in the kitty keyboard protocol, and their final bytes in application
// keypad mode (VIM-22).
const KEYPAD = {
  Numpad0: [57399, "p"], Numpad1: [57400, "q"], Numpad2: [57401, "r"], Numpad3: [57402, "s"],
  Numpad4: [57403, "t"], Numpad5: [57404, "u"], Numpad6: [57405, "v"], Numpad7: [57406, "w"],
  Numpad8: [57407, "x"], Numpad9: [57408, "y"], NumpadDecimal: [57409, "n"], NumpadDivide: [57410, "o"],
  NumpadMultiply: [57411, "j"], NumpadSubtract: [57412, "m"], NumpadAdd: [57413, "k"],
  NumpadEnter: [57414, "M"], NumpadEqual: [57415, "X"], NumpadComma: [57416, "l"],
};

// What a physical key types on a US layout, unshifted and shifted. Option-as-Meta sends the
// layout's character, because the event's own `key` is the special character Option would type.
// The platform supplies the user's layout; this is the fallback.
const US_KEYS = {
  Backquote: "`~", Minus: "-_", Equal: "=+", BracketLeft: "[{", BracketRight: "]}", Backslash: "\\|",
  Semicolon: ";:", Quote: "'\"", Comma: ",<", Period: ".>", Slash: "/?", Space: "  ",
};
const SHIFTED_DIGITS = ")!@#$%^&*(";

/**
 * Whether Option acts as Meta for this key press: some Option key that is down is set to Meta
 * (TERM-12). `down` tracks which Option keys are held; `settings` holds each one's setting,
 * "meta" or "character".
 *
 * @param {{AltLeft: boolean, AltRight: boolean}} down
 * @param {{leftOptionKey?: string, rightOptionKey?: string}} settings
 */
export function optionIsMeta(down, settings) {
  return (down.AltLeft && settings.leftOptionKey === "meta") || (down.AltRight && settings.rightOptionKey === "meta");
}

/**
 * Returns the bytes for a key press, or null to leave it to the input element (or the menu).
 *
 * Programs choose some of the encoding (VIM-22): application cursor and keypad modes, and the
 * kitty keyboard protocol's disambiguate flag. With that flag, Esc and every ⌃ or Meta
 * combination name their key in a `CSI u` sequence, so ⌃I is not Tab and Esc can't be the start
 * of another sequence; text is typed as ever.
 *
 * @param {{key: string, code: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @param {{appCursor?: boolean, appKeypad?: boolean, disambiguate?: boolean, optionAsMeta?: boolean, layout?: Record<string, [string, string]>}} mode
 */
export function encodeKey(event, mode = {}) {
  const { key, code, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  // ⌘ shortcuts belong to the menu and the system.
  if (cmd) return null;

  const meta = alt && Boolean(mode.optionAsMeta);
  const withMeta = (bytes) => (meta ? "\x1b" + bytes : bytes);
  const modifier = 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0);
  // In the kitty protocol, as for text, Option counts only as Meta.
  const kitty = Boolean(mode.disambiguate);
  const kittyModifier = 1 + (shift ? 1 : 0) + (meta ? 2 : 0) + (ctrl ? 4 : 0);
  const csiU = (number) => `${CSI}${number}${kittyModifier > 1 ? `;${kittyModifier}` : ""}u`;

  const keypad = KEYPAD[code];
  if (keypad && kitty && (code === "NumpadEnter" || ctrl || meta)) return csiU(keypad[0]);
  if (keypad && !kitty && mode.appKeypad && modifier === 1) return SS3 + keypad[1];

  switch (key) {
    // Unmodified, these three keep their bytes under the kitty protocol, so a shell left with it
    // on still runs `reset`.
    case "Enter":
      return kitty && kittyModifier > 1 ? csiU(13) : withMeta("\r");
    case "Backspace":
      return kitty && kittyModifier > 1 ? csiU(127) : withMeta(ctrl ? "\x08" : "\x7f");
    case "Tab":
      if (kitty && kittyModifier > 1) return csiU(9);
      return shift ? CSI + "Z" : withMeta("\t");
    case "Escape":
      return kitty ? csiU(27) : "\x1b";
  }
  if (key in CURSOR_KEYS) {
    const final = CURSOR_KEYS[key];
    if (modifier > 1) return `${CSI}1;${modifier}${final}`;
    return (mode.appCursor && !kitty ? SS3 : CSI) + final;
  }
  if (key in TILDE_KEYS) {
    const n = TILDE_KEYS[key];
    return modifier > 1 ? `${CSI}${n};${modifier}~` : `${CSI}${n}~`;
  }
  // The kitty protocol moves F3 off `CSI R`, which is also the cursor position report.
  if (key === "F3" && kitty) return modifier > 1 ? `${CSI}13;${modifier}~` : `${CSI}13~`;
  if (key in SS3_KEYS) {
    const final = SS3_KEYS[key];
    return modifier > 1 ? `${CSI}1;${modifier}${final}` : (kitty ? CSI : SS3) + final;
  }

  if (kitty) {
    const base = (ctrl || meta) && baseChar(code, mode);
    return base ? csiU(base.codePointAt(0)) : null;
  }
  if (ctrl) {
    const control = controlChar(key, code);
    if (control !== null) return withMeta(control);
  }
  if (meta) {
    const base = metaChar(event, mode);
    if (base !== null) return "\x1b" + base;
  }
  return null;
}

/**
 * What the key of an Option-as-Meta press types on the user's layout, or null: the character Meta
 * goes with, rather than the special one Option itself would type (TERM-12).
 *
 * @param {{code: string, shiftKey: boolean}} event
 * @param {{layout?: Record<string, [string, string]>}} mode
 */
export function metaChar(event, mode = {}) {
  const { code, shiftKey: shift } = event;
  return mode.layout?.[code]?.[shift ? 1 : 0] ?? usChar(code, shift);
}

/**
 * The character a key types unshifted, to name it by in the kitty protocol: the user's layout's,
 * else the US layout's where that isn't ASCII, so ⌃C is ⌃C on any layout, as legacy ⌃ keys are.
 */
function baseChar(code, mode) {
  const own = mode.layout?.[code]?.[0];
  if (own && /^[\x20-\x7e]$/.test(own)) return own;
  return usChar(code, false);
}

function controlChar(key, code) {
  // Prefer the layout's letter, so ⌃A is ⌃A on AZERTY too.
  const letter = /^[a-z]$/i.test(key) ? key.toUpperCase() : /^Key[A-Z]$/.test(code) ? code[3] : null;
  if (letter) return String.fromCharCode(letter.charCodeAt(0) - 64);
  switch (code) {
    case "Space":
    case "Digit2":
      return "\x00";
    case "BracketLeft":
    case "Digit3":
      return "\x1b";
    case "Backslash":
    case "Digit4":
      return "\x1c";
    case "BracketRight":
    case "Digit5":
      return "\x1d";
    case "Digit6":
      return "\x1e";
    case "Minus":
    case "Slash":
    case "Digit7":
      return "\x1f";
    case "Digit8":
      return "\x7f";
  }
  return null;
}

function usChar(code, shift) {
  if (/^Key[A-Z]$/.test(code)) return shift ? code[3] : code[3].toLowerCase();
  if (/^Digit\d$/.test(code)) return shift ? SHIFTED_DIGITS[Number(code[5])] : code[5];
  const pair = US_KEYS[code];
  return pair ? pair[shift ? 1 : 0] : null;
}

/**
 * Holds typing or a paste for a shell that isn't ready yet, to send once it is (SPL-04). Typed
 * text joins the text before it; a paste stays separate, because it is sent as a paste.
 *
 * @param {({text: string} | {paste: string})[]} pending
 * @param {{text: string} | {paste: string}} item
 */
export function holdInput(pending, item) {
  const last = pending.at(-1);
  if ("text" in item && last && "text" in last) last.text += item.text;
  else pending.push({ ...item });
}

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
