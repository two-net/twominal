// The Settings window's logic that needs no window (SET-01, SET-03, SET-05): which control each
// setting gets, where each problem in the settings file belongs, the abbreviations table as the
// editor's rows, the shortcuts as the Keyboard section lists them, and a key pressed while
// recording as an accelerator.
//
// This module is plain data and pure functions, tested without a window.

/** Settings that need a control of their own, rather than the one their type gives. */
const SPECIAL = {
  "text.font-family": "font",
  "text.font-features": "features",
  "appearance.colors.dark": "colors",
  "appearance.colors.light": "colors",
  "command-line.abbreviations": "abbreviations",
  "keyboard.shortcuts": "shortcuts",
  "shell.path": "shell",
};

const BY_TYPE = { bool: "check", choice: "select", integer: "number", number: "number", text: "text" };

/**
 * The control the window shows for a setting of the field table: `check`, `select`, `number`,
 * `text`, or one of the special ones above. A table without one is edited in the file only.
 *
 * @param {{key: string, type: string}} field
 */
export function controlFor(field) {
  return SPECIAL[field.key] ?? BY_TYPE[field.type] ?? "file";
}

/** The number typed in a field, or null while it isn't one yet. */
export function readNumber(text) {
  const trimmed = String(text ?? "").trim();
  const number = Number(trimmed);
  return trimmed && Number.isFinite(number) ? number : null;
}

/**
 * Sorts the settings file's problems by the setting they belong to. A problem with a table's
 * entry, such as `command-line.abbreviations.gco`, belongs to the table. Those that belong to no
 * setting, with the file as a whole or with a key that isn't a setting, are `other`.
 *
 * @param {{key: string, message: string}[]} problems
 * @param {string[]} keys every setting's key
 */
export function problemsByField(problems, keys) {
  const byField = new Map();
  const other = [];
  for (const problem of problems ?? []) {
    const key = keys.find((candidate) => problem.key === candidate || problem.key.startsWith(`${candidate}.`));
    if (!key) {
      other.push(problem);
      continue;
    }
    if (!byField.has(key)) byField.set(key, []);
    byField.get(key).push(problem);
  }
  return { byField, other };
}

/**
 * What a setting's field says about a problem the file has with it: that the default stands in
 * for a value, or that a table's entry is left out.
 *
 * @param {{key: string, message: string}} problem
 * @param {string} key the setting's key
 */
export function problemText(problem, key) {
  if (problem.key === key) return `In the settings file, this ${problem.message}. The default is used instead.`;
  const entry = problem.key.slice(key.length + 1);
  return `In the settings file, ${entry}: ${problem.message}. It’s left out.`;
}

/** A problem that belongs to no setting, as the list at the top of the window says it. */
export function otherProblemText(problem) {
  return problem.key ? `${problem.key} ${problem.message}` : `The settings file: ${problem.message}`;
}

/** The sections with a problem in the settings file, to mark in the sidebar. */
export function sectionsWithProblems(problems) {
  return new Set((problems ?? []).map((problem) => problem.key.split(".")[0]).filter(Boolean));
}

/**
 * The abbreviations table of the settings file as the editor's rows (SCL-52).
 *
 * @param {Record<string, string | {expansion?: string, description?: string, anywhere?: boolean}>} table
 * @returns {{name: string, expansion: string, description: string, anywhere: boolean}[]}
 */
export function abbreviationRows(table) {
  return Object.entries(table ?? {}).map(([name, value]) =>
    typeof value === "string"
      ? { name, expansion: value, description: "", anywhere: false }
      : {
          name,
          expansion: String(value?.expansion ?? ""),
          description: String(value?.description ?? ""),
          anywhere: Boolean(value?.anywhere),
        },
  );
}

/**
 * The editor's abbreviations as the settings file's table: the expansion alone, or with a
 * description and where it expands when they aren't the defaults.
 *
 * @param {{name: string, expansion: string, description: string, anywhere: boolean}[]} abbreviations
 */
export function abbreviationsTable(abbreviations) {
  const table = {};
  for (const { name, expansion, description, anywhere } of abbreviations) {
    if (!description && !anywhere) {
      table[name] = expansion;
      continue;
    }
    const entry = { expansion };
    if (description) entry.description = description;
    if (anywhere) entry.anywhere = true;
    table[name] = entry;
  }
  return table;
}

/**
 * The shortcuts as the Keyboard section lists them (SET-05), in the menu's groups. The menu's
 * own items can be rebound; the standard macOS items and the command line's keys are listed so
 * that the user sees what a key already does.
 *
 * @param {{id: string, label: string, group: string, display: string|null, defaultDisplay: string|null, customized: boolean, kind: string}[]} bindings
 */
export function shortcutGroups(bindings) {
  const groups = new Map();
  for (const binding of bindings ?? []) {
    const editable = binding.kind === "custom";
    if (!editable && !binding.display) continue;
    if (!groups.has(binding.group)) groups.set(binding.group, []);
    groups.get(binding.group).push({
      id: binding.id,
      label: binding.label,
      display: binding.display,
      defaultDisplay: binding.defaultDisplay,
      customized: binding.customized,
      editable,
    });
  }
  return [...groups].map(([name, rows]) => ({ name, rows }));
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
