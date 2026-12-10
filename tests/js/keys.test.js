import assert from "node:assert/strict";
import { test } from "node:test";

import { encodeKey, optionIsMeta } from "../../src/js/keys.js";
import { acceleratorFromEvent, chordName, commandKey, menuKey, modifierGlyphs } from "../../src/js/shortcuts.js";

const key = (key, code = key, mods = {}) => ({
  key,
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

test("editing keys", () => {
  assert.equal(encodeKey(key("Enter")), "\r");
  assert.equal(encodeKey(key("Backspace")), "\x7f");
  assert.equal(encodeKey(key("Tab")), "\t");
  assert.equal(encodeKey(key("Tab", "Tab", { shiftKey: true })), "\x1b[Z");
  assert.equal(encodeKey(key("Escape")), "\x1b");
  assert.equal(encodeKey(key("Delete")), "\x1b[3~");
  assert.equal(encodeKey(key("PageUp")), "\x1b[5~");
});

test("cursor keys follow application cursor mode and modifiers", () => {
  assert.equal(encodeKey(key("ArrowUp")), "\x1b[A");
  assert.equal(encodeKey(key("ArrowUp"), { appCursor: true }), "\x1bOA");
  assert.equal(encodeKey(key("ArrowLeft", "ArrowLeft", { shiftKey: true })), "\x1b[1;2D");
  assert.equal(encodeKey(key("ArrowRight", "ArrowRight", { altKey: true }), { appCursor: true }), "\x1b[1;3C");
  assert.equal(encodeKey(key("Home")), "\x1b[H");
});

test("function keys", () => {
  assert.equal(encodeKey(key("F1")), "\x1bOP");
  assert.equal(encodeKey(key("F5")), "\x1b[15~");
  assert.equal(encodeKey(key("F12", "F12", { ctrlKey: true })), "\x1b[24;5~");
});

test("control combinations", () => {
  assert.equal(encodeKey(key("c", "KeyC", { ctrlKey: true })), "\x03");
  assert.equal(encodeKey(key("q", "KeyA", { ctrlKey: true })), "\x11", "uses the layout's letter");
  assert.equal(encodeKey(key("[", "BracketLeft", { ctrlKey: true })), "\x1b");
  assert.equal(encodeKey(key(" ", "Space", { ctrlKey: true })), "\x00");
  assert.equal(encodeKey(key("Backspace", "Backspace", { ctrlKey: true })), "\x08");
});

test("Option is Meta only when the mode says so", () => {
  const optionB = key("∫", "KeyB", { altKey: true });
  assert.equal(encodeKey(optionB, { optionAsMeta: true }), "\x1bb");
  assert.equal(encodeKey(optionB, { optionAsMeta: false }), null, "types ∫ through the input element");
  assert.equal(encodeKey(key("¯", "Period", { altKey: true, shiftKey: true }), { optionAsMeta: true }), "\x1b>");
  assert.equal(encodeKey(key("Backspace", "Backspace", { altKey: true }), { optionAsMeta: true }), "\x1b\x7f");
});

test("Meta sends the character of the user's own keyboard layout", () => {
  // On Dvorak, the key in the US "B" position types "x".
  const dvorak = { KeyB: ["x", "X"], Period: ["v", "V"] };
  assert.equal(encodeKey(key("≈", "KeyB", { altKey: true }), { optionAsMeta: true, layout: dvorak }), "\x1bx");
  assert.equal(
    encodeKey(key("◊", "Period", { altKey: true, shiftKey: true }), { optionAsMeta: true, layout: dvorak }),
    "\x1bV",
  );
  assert.equal(
    encodeKey(key("∂", "KeyD", { altKey: true }), { optionAsMeta: true, layout: dvorak }),
    "\x1bd",
    "keys missing from the layout fall back to US positions",
  );
});

test("each Option key is Meta or Character by its own setting", () => {
  const defaults = { leftOptionKey: "meta", rightOptionKey: "character" };
  assert.equal(optionIsMeta({ AltLeft: true, AltRight: false }, defaults), true);
  assert.equal(optionIsMeta({ AltLeft: false, AltRight: true }, defaults), false);
  assert.equal(optionIsMeta({ AltLeft: false, AltRight: false }, defaults), false);
  const swapped = { leftOptionKey: "character", rightOptionKey: "meta" };
  assert.equal(optionIsMeta({ AltLeft: true, AltRight: false }, swapped), false);
  assert.equal(optionIsMeta({ AltLeft: false, AltRight: true }, swapped), true);
});

test("printable text and ⌘ shortcuts are left alone", () => {
  assert.equal(encodeKey(key("a", "KeyA")), null);
  assert.equal(encodeKey(key("é", "KeyE")), null);
  assert.equal(encodeKey(key("t", "KeyT", { metaKey: true })), null);
  assert.equal(encodeKey(key("ArrowUp", "ArrowUp", { metaKey: true })), null);
});

test("Esc and Meta keys go out at once, with nothing held back for what may follow", () => {
  // VIM-21: the bytes are the whole key press, so a program like Vim sees it straight away.
  assert.equal(encodeKey(key("Escape")), "\x1b");
  assert.equal(encodeKey(key("Escape", "Escape", { altKey: true }), { optionAsMeta: true }), "\x1b");
  assert.equal(encodeKey(key("å", "KeyA", { altKey: true }), { optionAsMeta: true }), "\x1ba");
});

test("the keypad sends its own codes in application keypad mode", () => {
  const appKeypad = { appKeypad: true };
  const codes = {
    Numpad0: "p", Numpad5: "u", Numpad9: "y", NumpadDecimal: "n", NumpadDivide: "o", NumpadMultiply: "j",
    NumpadSubtract: "m", NumpadAdd: "k", NumpadEqual: "X", NumpadComma: "l",
  };
  for (const [code, final] of Object.entries(codes)) {
    assert.equal(encodeKey(key("0", code), appKeypad), `\x1bO${final}`, code);
  }
  assert.equal(encodeKey(key("Enter", "NumpadEnter"), appKeypad), "\x1bOM");
  // Otherwise, and with a modifier, the keypad types as the main keys do.
  assert.equal(encodeKey(key("1", "Numpad1")), null);
  assert.equal(encodeKey(key("Enter", "NumpadEnter")), "\r");
  assert.equal(encodeKey(key("1", "Numpad1", { shiftKey: true }), appKeypad), null);
});

test("with the kitty protocol's disambiguate flag, ⌃ and Meta keys name their key", () => {
  const kitty = { disambiguate: true, optionAsMeta: true };
  const cases = [
    [key("Escape"), "\x1b[27u"],
    [key("Escape", "Escape", { shiftKey: true }), "\x1b[27;2u"],
    // ⌃I is not Tab, and ⌃[ is not Esc.
    [key("i", "KeyI", { ctrlKey: true }), "\x1b[105;5u"],
    [key("Tab"), "\t"],
    [key("[", "BracketLeft", { ctrlKey: true }), "\x1b[91;5u"],
    [key("c", "KeyC", { ctrlKey: true }), "\x1b[99;5u"],
    [key("A", "KeyA", { ctrlKey: true, shiftKey: true }), "\x1b[97;6u"],
    [key("å", "KeyA", { altKey: true }), "\x1b[97;3u"],
    [key("Å", "KeyA", { altKey: true, shiftKey: true }), "\x1b[97;4u"],
    [key("å", "KeyA", { altKey: true, ctrlKey: true }), "\x1b[97;7u"],
    [key(" ", "Space", { ctrlKey: true }), "\x1b[32;5u"],
    // Enter, Tab and Backspace keep their bytes alone, so `reset` still runs.
    [key("Enter"), "\r"],
    [key("Backspace"), "\x7f"],
    [key("Enter", "Enter", { shiftKey: true }), "\x1b[13;2u"],
    [key("Enter", "Enter", { ctrlKey: true }), "\x1b[13;5u"],
    [key("Tab", "Tab", { shiftKey: true }), "\x1b[9;2u"],
    [key("Backspace", "Backspace", { altKey: true }), "\x1b[127;3u"],
    // Cursor and function keys keep their CSI forms; F3 moves off `CSI R`.
    [key("ArrowUp"), "\x1b[A"],
    [key("ArrowUp", "ArrowUp", { ctrlKey: true }), "\x1b[1;5A"],
    [key("F1"), "\x1b[P"],
    [key("F3"), "\x1b[13~"],
    [key("F3", "F3", { shiftKey: true }), "\x1b[13;2~"],
    [key("F5"), "\x1b[15~"],
    [key("Enter", "NumpadEnter"), "\x1b[57414u"],
    [key("1", "Numpad1", { ctrlKey: true }), "\x1b[57400;5u"],
  ];
  for (const [event, bytes] of cases) {
    const mods = ["ctrlKey", "altKey", "shiftKey"].filter((name) => event[name]).join("+");
    assert.equal(encodeKey(event, kitty), bytes, `${mods} ${event.key}`);
  }
  // Application cursor mode no longer turns cursor keys into SS3.
  assert.equal(encodeKey(key("ArrowUp"), { ...kitty, appCursor: true }), "\x1b[A");
});

test("with the kitty protocol, text is still typed through the input element", () => {
  const kitty = { disambiguate: true, optionAsMeta: false };
  assert.equal(encodeKey(key("a", "KeyA"), kitty), null);
  assert.equal(encodeKey(key("A", "KeyA", { shiftKey: true }), kitty), null);
  assert.equal(encodeKey(key("1", "Numpad1"), kitty), null);
  assert.equal(encodeKey(key("å", "KeyA", { altKey: true }), kitty), null, "Option types å");
  assert.equal(encodeKey(key("Escape", "Escape", { altKey: true }), kitty), "\x1b[27u");
});

test("with the kitty protocol, ⌃ keys are named as on a US keyboard where the layout isn't ASCII", () => {
  const kitty = { disambiguate: true };
  const russian = { KeyC: ["с", "С"] };
  assert.equal(encodeKey(key("с", "KeyC", { ctrlKey: true }), { ...kitty, layout: russian }), "\x1b[99;5u");
  const azerty = { KeyQ: ["a", "A"] };
  assert.equal(encodeKey(key("a", "KeyQ", { ctrlKey: true }), { ...kitty, layout: azerty }), "\x1b[97;5u");
});

test("accelerators compare in any spelling", () => {
  assert.equal(chordName("CmdOrCtrl+Shift+KeyT"), "Cmd+Shift+T");
  assert.equal(chordName("Shift+Ctrl+Tab"), "Ctrl+Shift+Tab");
  assert.equal(chordName("Option+Control+ArrowUp"), "Ctrl+Alt+Up");
  assert.equal(chordName("Cmd+Digit9"), "Cmd+9");
});

test("a menu item's ⌃ or ⌥ shortcut goes to the menu, not the program (USA-02)", () => {
  const press = (code, mods = {}) => ({ code, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods });
  const bindings = [
    { id: "show-next-tab", accelerator: "Ctrl+Tab", kind: "custom" },
    { id: "show-prev-tab", accelerator: "Ctrl+Shift+Tab", kind: "custom" },
    { id: "new-tab", accelerator: "CmdOrCtrl+T", kind: "custom" },
    { id: "find", accelerator: "Ctrl+Alt+KeyF", kind: "custom" },
    { id: "unbound", accelerator: null, kind: "custom" },
    { id: "complete", accelerator: null, kind: "key" },
  ];
  assert.equal(menuKey(press("Tab", { ctrlKey: true }), bindings), "show-next-tab");
  assert.equal(menuKey(press("Tab", { ctrlKey: true, shiftKey: true }), bindings), "show-prev-tab");
  assert.equal(menuKey(press("KeyF", { ctrlKey: true, altKey: true }), bindings), "find", "a rebind to ⌃⌥F");
  assert.equal(menuKey(press("Tab"), bindings), null, "Tab completes");
  assert.equal(menuKey(press("Tab", { altKey: true }), bindings), null);
  assert.equal(menuKey(press("KeyF", { ctrlKey: true }), bindings), null, "⌃F is the program's");
  assert.equal(menuKey(press("KeyT", { metaKey: true }), bindings), null, "⌘ keys reach the menu by themselves");
  assert.equal(menuKey(press("ShiftLeft", { shiftKey: true }), bindings), null);
  assert.equal(menuKey(press("Tab", { ctrlKey: true }), []), null, "unbound, ⌃⇥ is the program's");
});

// Linux and Windows (POR-01): Alt is Meta with the key's own character, AltGr types, and the
// app's shortcuts are written out.

test("off the Mac, Alt sends Meta with the character the key types", () => {
  const pc = { optionAsMeta: true, pc: true };
  // AZERTY: the key in Q's place types "a", and Alt leaves it so.
  assert.equal(encodeKey(key("a", "KeyQ", { altKey: true }), pc), "\x1ba");
  assert.equal(encodeKey(key("B", "KeyB", { altKey: true, shiftKey: true }), pc), "\x1bB");
});

test("AltGr types its character, though Windows says Ctrl and Alt are held", () => {
  const altGr = { ...key("@", "KeyQ", { ctrlKey: true, altKey: true }), getModifierState: (name) => name === "AltGraph" };
  assert.equal(encodeKey(altGr, { optionAsMeta: true, pc: true }), null);
  // Ctrl and Alt without AltGr are a control key with Meta.
  const ctrlAlt = { ...key("q", "KeyQ", { ctrlKey: true, altKey: true }), getModifierState: () => false };
  assert.equal(encodeKey(ctrlAlt, { optionAsMeta: true, pc: true }), "\x1b\x11");
});

test("off the Mac, shortcuts are recorded and shown written out, and ⌘ is the system's", () => {
  const press = (code, mods) => ({ code, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods });
  assert.deepEqual(acceleratorFromEvent(press("KeyT", { ctrlKey: true, shiftKey: true }), true), {
    accelerator: "Ctrl+Shift+T",
    display: "Ctrl+Shift+T",
    bindable: true,
  });
  assert.equal(acceleratorFromEvent(press("PageDown", { ctrlKey: true }), true).display, "Ctrl+Page Down");
  assert.equal(acceleratorFromEvent(press("KeyT", { metaKey: true }), true).bindable, false);
  assert.equal(modifierGlyphs(press("KeyT", { ctrlKey: true, altKey: true }), true), "Ctrl+Alt+");
  assert.ok(commandKey(press("KeyT", { ctrlKey: true }), true));
  assert.ok(!commandKey(press("KeyT", { metaKey: true }), true));
  assert.ok(commandKey(press("KeyT", { metaKey: true }), false));
  const bindings = [{ id: "new-tab", accelerator: "Ctrl+Shift+T", kind: "custom" }];
  assert.equal(menuKey(press("KeyT", { ctrlKey: true, shiftKey: true }), bindings), "new-tab");
  assert.equal(menuKey(press("KeyT", { ctrlKey: true }), bindings), null, "Ctrl+T is the terminal's");
});
