// Session (§6): the keys a program hears, encoded as a terminal sends them. Printable text arrives
// through the input element instead, so keyboard layouts, dead keys and input methods keep working
// (TERM-12). Which keys go to the program at all is input.js's to say.
//
// Interface: encodeKey, metaChar, optionIsMeta.

import { MAC } from "./ipc.js";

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
 * @param {{appCursor?: boolean, appKeypad?: boolean, disambiguate?: boolean, optionAsMeta?: boolean, layout?: Record<string, [string, string]>, pc?: boolean}} mode
 *   `pc`: keys as Linux and Windows report them, on any computer, for tests
 */
export function encodeKey(event, mode = {}) {
  const { key, code, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  // ⌘ shortcuts belong to the menu and the system.
  if (cmd) return null;
  // AltGr types a character, though Windows reports it as Ctrl and Alt held.
  if ((mode.pc ?? !MAC) && event.getModifierState?.("AltGraph")) return null;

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
 * @param {{layout?: Record<string, [string, string]>, pc?: boolean}} mode
 */
export function metaChar(event, mode = {}) {
  const { key, code, shiftKey: shift } = event;
  // Off the Mac, Alt leaves the key's character as it is.
  if ((mode.pc ?? !MAC) && [...(key ?? "")].length === 1) return key;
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
