// The Settings window (SET-01): every setting, by section. A change is saved to the settings file
// at once and every window follows (SET-02); a value the backend refuses says why where it was
// typed. Each section can go back to its defaults (SET-04), the Keyboard section rebinds the
// menu's shortcuts (SET-05), and Advanced exports and imports the file (SET-06). The settings and
// their sections come from the backend's field table, so the window, the file and the README list
// the same ones. Edits made to the file elsewhere show here as they apply.

import { tabIndexFor } from "./actions.js";
import { confirmDialog } from "./dialogs.js";
import { familyOptions, formatFeatures, isFeatureTag, parseFeatures } from "./fonts.js";
import { MAC, closeWindow, invoke, listenAll, listenHere } from "./ipc.js";
import { changeAppearance } from "./motion.js";
import { AbbreviationsEditor, FontPreview, ShortcutsEditor } from "./settings-editors.js";
import {
  abbreviationRows,
  abbreviationsTable,
  controlFor,
  otherProblemText,
  problemText,
  problemsByField,
  readNumber,
  sectionsWithProblems,
} from "./settings-form.js";
import { menuKey } from "./shortcuts.js";

const root = document.documentElement;
const tablist = document.querySelector(".section-tabs");
const panels = document.querySelector(".panels");
const banner = document.querySelector(".file-problems");
const confirmElement = document.getElementById("confirm");

let state = await invoke("settings_state");
const keys = state.sections.flatMap((section) => section.fields.map((field) => field.key));

/** Every setting's control, by key. */
const controls = new Map();

let ids = 0;
const nextId = (prefix) => `${prefix}-${++ids}`;

function element(tag, className, text) {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

function actionButton(text, run, className = "secondary") {
  const made = element("button", className, text);
  made.type = "button";
  made.addEventListener("click", run);
  return made;
}

function plainInput(type = "text") {
  const input = document.createElement("input");
  input.type = type;
  for (const [attribute, setting] of [
    ["autocapitalize", "off"],
    ["autocomplete", "off"],
    ["autocorrect", "off"],
    ["spellcheck", "false"],
  ]) {
    input.setAttribute(attribute, setting);
  }
  return input;
}

/**
 * A setting's row: its label, the control, a line of help and a line for what is wrong. What the
 * user typed and the backend refused is shown first; else what the file has wrong.
 */
class Control {
  constructor(field, kind) {
    this.field = field;
    this.kind = kind;
    this.element = element("div", `setting setting-${kind}`);
    this.element.dataset.key = field.key;
    this.local = null;
    this.file = [];
    this.input = null;
    this.problem = element("p", "problem");
    this.problem.id = nextId("problem");
    this.problem.hidden = true;
  }

  /** Adds the help and problem lines, described by the control's input. */
  finish(input = this.input) {
    const described = [];
    if (this.field.help) {
      const help = element("p", "help", this.field.help);
      help.id = nextId("help");
      this.element.append(help);
      described.push(help.id);
    }
    this.element.append(this.problem);
    described.push(this.problem.id);
    input?.setAttribute("aria-describedby", described.join(" "));
    return this;
  }

  /** A label for `input`, above it. */
  label(input) {
    input.id = nextId("field");
    const label = element("label", "label", this.field.label);
    label.htmlFor = input.id;
    return label;
  }

  /** Saves the setting as `value`, or says why the backend refused it. */
  async set(value) {
    try {
      await invoke("settings_set", { key: this.field.key, value });
      this.local = null;
      this.dirty = false;
    } catch (error) {
      this.local = `${String(error).replace(/^\w/, (first) => first.toUpperCase())}.`;
    }
    this.showProblem();
  }

  showProblem() {
    const text = this.local ?? this.file.join(" ");
    this.problem.hidden = !text;
    this.problem.textContent = text;
    if (!this.input) return;
    if (text) this.input.setAttribute("aria-invalid", "true");
    else this.input.removeAttribute("aria-invalid");
  }

  /** Whether the user is typing in the field: what the settings say then waits. */
  typing() {
    return this.dirty && document.activeElement === this.input;
  }

  update() {}
}

function checkControl(field) {
  const control = new Control(field, "check");
  const input = (control.input = document.createElement("input"));
  input.type = "checkbox";
  input.id = nextId("field");
  const label = element("label", "check");
  label.append(input, ` ${field.label}`);
  control.element.append(label);
  input.addEventListener("change", () => control.set(input.checked));
  control.update = (value) => (input.checked = Boolean(value));
  return control.finish();
}

function selectControl(field) {
  const control = new Control(field, "select");
  const select = (control.input = document.createElement("select"));
  for (const { value, label } of field.choices) {
    const option = element("option", "", label);
    option.value = value;
    select.append(option);
  }
  control.element.append(control.label(select), select);
  select.addEventListener("change", () => control.set(select.value));
  control.update = (value) => (select.value = value);
  return control.finish();
}

function numberControl(field) {
  const control = new Control(field, "number");
  const input = (control.input = plainInput("number"));
  input.min = String(field.min);
  input.max = String(field.max);
  input.step = String(field.step ?? 1);
  control.element.append(control.label(input), input);
  // A number applies once typing pauses, so each digit doesn't refit every window.
  let timer = 0;
  const inRange = (number) => number !== null && number >= field.min && number <= field.max;
  input.addEventListener("input", () => {
    control.dirty = true;
    clearTimeout(timer);
    const number = readNumber(input.value);
    if (inRange(number)) timer = setTimeout(() => control.set(number), 300);
  });
  input.addEventListener("change", () => {
    clearTimeout(timer);
    const number = readNumber(input.value);
    if (number === null) {
      control.local = `Type a number from ${field.min.toLocaleString()} to ${field.max.toLocaleString()}.`;
      control.showProblem();
      return;
    }
    control.set(number);
  });
  control.update = (value) => {
    if (!control.typing()) input.value = String(value);
  };
  return control.finish();
}

function textControl(field, { mono = false, read = (text) => text, write = (value) => value, check } = {}) {
  const control = new Control(field, "text");
  const input = (control.input = plainInput());
  if (mono) input.classList.add("mono");
  control.element.append(control.label(input), input);
  input.addEventListener("input", () => (control.dirty = true));
  input.addEventListener("change", () => {
    const wrong = check?.(input.value);
    if (wrong) {
      control.local = wrong;
      control.showProblem();
      return;
    }
    control.set(read(input.value));
  });
  control.update = (value) => {
    if (!control.typing()) input.value = write(value);
  };
  return control.finish();
}

/** The font families: the bundled one, then those installed (FNT-01). */
function fontControl(field) {
  const control = new Control(field, "select");
  const select = (control.input = document.createElement("select"));
  control.element.append(control.label(select), select);
  let installed = [];
  let current = null;
  const fill = (family) => {
    current = family;
    const options = familyOptions(installed, family).map(({ value, label }) => {
      const option = element("option", "", label);
      option.value = value;
      return option;
    });
    select.replaceChildren(...options);
    select.value = family;
  };
  invoke("fonts_monospaced")
    .then((families) => {
      installed = families;
      if (current !== null) fill(current);
    })
    .catch((error) => console.warn(error));
  select.addEventListener("change", () => control.set(select.value));
  control.update = (value) => fill(value);
  return control.finish();
}

/** The shell: any absolute path, with the installed shells offered (SI-01, SPL-09). */
function shellControl(field) {
  const control = textControl(field, { mono: true, read: (text) => text.trim() });
  const list = document.createElement("datalist");
  list.id = nextId("shells");
  control.input.setAttribute("list", list.id);
  control.input.placeholder = "Login shell";
  control.input.after(list);
  invoke("shells_list")
    .then(({ shells, account }) => {
      if (account) control.input.placeholder = `${account} (login shell)`;
      list.replaceChildren(
        ...shells.map((path) => {
          const option = document.createElement("option");
          option.value = path;
          return option;
        }),
      );
    })
    .catch((error) => console.warn(error));
  return control;
}

/** OpenType features as the user types them, `ss01 zero -calt` (FNT-05). */
function featuresControl(field) {
  return textControl(field, {
    mono: true,
    read: parseFeatures,
    write: formatFeatures,
    check: (text) => {
      const wrong = String(text)
        .split(/[\s,]+/)
        .filter(Boolean)
        .find((word) => !isFeatureTag(/^[-+]/.test(word) ? word.slice(1) : word));
      return wrong ? `“${wrong}” isn’t a feature tag, which has four characters, such as ss01.` : null;
    },
  });
}

/** Colours are set in the file only (THM-09); the window says which. */
function colorsControl(field) {
  const control = new Control(field, "colors");
  const value = element("p", "value");
  control.element.append(element("span", "label", field.label), value);
  control.update = (colors) => {
    const tokens = Object.keys(colors ?? {});
    value.textContent = tokens.length ? tokens.join(", ") : "None replaced";
  };
  return control.finish();
}

function abbreviationsControl(field) {
  const control = new Control(field, "table");
  control.element.append(element("span", "label", field.label));
  const intro = element("p", "help");
  const undo = state.bindings?.find((binding) => binding.id === "undo")?.display;
  intro.innerHTML =
    `Type an abbreviation where a command goes, then Space or <kbd>${MAC ? "↩" : "Enter"}</kbd>, and it becomes what it expands to. ` +
    `<kbd>${MAC ? "⇧Space" : "Shift+Space"}</kbd> types a space without expanding it` +
    (undo ? `, and <kbd>${undo}</kbd> takes an expansion back.` : ".");
  control.element.append(intro);
  const editor = new AbbreviationsEditor(control.element, (valid) => control.set(abbreviationsTable(valid)));
  control.update = (table) => editor.update(abbreviationRows(table));
  return control.finish(null);
}

const shortcuts = { editor: null };

function shortcutsControl(field) {
  const control = new Control(field, "table");
  control.element.append(element("span", "label", field.label));
  const intro = element("p", "help");
  intro.innerHTML =
    `Choose a shortcut, then press the keys for its new one. <kbd>${MAC ? "⎋" : "Esc"}</kbd> stops recording, and <kbd>${MAC ? "⌫" : "Backspace"}</kbd> removes the shortcut. ` +
    (MAC
      ? "The keys of macOS’s own menu items and of the command line can’t be changed here."
      : "The keys of the command line can’t be changed here.");
  control.element.append(intro);
  shortcuts.editor = new ShortcutsEditor(control.element, {
    bind: (id, accelerator, replace) => invoke("keymap_bind", { id, accelerator, replace }),
    recording: (on) => invoke("keymap_recording", { on }).catch((error) => console.warn(error)),
  });
  return control.finish(null);
}

const BUILD = {
  check: checkControl,
  select: selectControl,
  number: numberControl,
  text: (field) => textControl(field, { mono: field.key === "vim.escape-keys" }),
  font: fontControl,
  shell: shellControl,
  features: featuresControl,
  colors: colorsControl,
  abbreviations: abbreviationsControl,
  shortcuts: shortcutsControl,
  file: colorsControl,
};

// What some sections have besides their settings.

const fontPreview = { preview: null };

const EXTRAS = {
  appearance(panel) {
    const row = element("div", "setting row-actions");
    row.append(actionButton("Edit Colours in Settings File", () => openFile()));
    panel.append(row);
  },
  text(panel) {
    const row = element("div", "setting");
    row.append(element("span", "label", "Preview"));
    fontPreview.preview = new FontPreview(row);
    panel.append(row);
  },
  "command-line"(panel) {
    const row = element("div", "setting");
    row.append(element("span", "label", "History"));
    const actions = element("div", "row-actions");
    actions.append(actionButton("Clear History…", () => clearHistory()));
    row.append(
      actions,
      element("p", "help", "Twominal forgets every command it has kept. The shell’s own history files stay as they are."),
    );
    panel.append(row);
  },
  advanced(panel) {
    const file = element("div", "setting");
    file.append(element("span", "label", "Settings file"), element("p", "value mono file-path", state.path ?? ""));
    const fileActions = element("div", "row-actions");
    fileActions.append(
      actionButton("Open in Editor", () => openFile()),
      actionButton(MAC ? "Show in Finder" : "Show in Folder", () => invoke("settings_reveal_file").catch(showError)),
    );
    file.append(
      fileActions,
      element("p", "help", "Edits to the file apply as soon as it is saved. A line taken out goes back to its default."),
    );
    const share = element("div", "setting");
    share.append(element("span", "label", "Export and import"));
    const shareActions = element("div", "row-actions");
    const status = element("p", "status");
    status.setAttribute("role", "status");
    shareActions.append(
      actionButton("Export…", () => exportSettings(status)),
      actionButton("Import…", () => importSettings(status)),
    );
    share.append(
      shareActions,
      status,
      element("p", "help", "Export saves a copy of the settings file, to keep or to use on another computer."),
    );
    panel.append(file, share);
  },
};

// The sections, as tabs down the side (USA-01: every one is reached with the keyboard).

function buildSections() {
  for (const section of state.sections) {
    const tab = element("button", "section-tab");
    tab.type = "button";
    tab.id = `tab-${section.key}`;
    tab.dataset.section = section.key;
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-controls", `panel-${section.key}`);
    tab.tabIndex = -1;
    tab.append(element("span", "section-name", section.label), element("span", "problem-dot"));
    tablist.append(tab);

    const panel = element("section", "panel");
    panel.id = `panel-${section.key}`;
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", tab.id);
    panel.hidden = true;
    panel.append(element("h2", "", section.label));
    const form = element("div", "form");
    for (const field of section.fields) {
      const control = BUILD[controlFor(field)](field);
      controls.set(field.key, control);
      form.append(control.element);
    }
    EXTRAS[section.key]?.(form);
    const footer = element("div", "panel-actions");
    footer.append(actionButton("Restore Defaults", () => restoreDefaults(section)));
    panel.append(form, footer);
    panels.append(panel);
  }
}

let current = null;

/** Shows section `key`, and moves focus to its tab when `focus`. */
function showSection(key, focus = false) {
  if (!state.sections.some((section) => section.key === key)) key = state.sections[0].key;
  current = key;
  for (const tab of tablist.children) {
    const selected = tab.dataset.section === key;
    tab.setAttribute("aria-selected", String(selected));
    tab.tabIndex = selected ? 0 : -1;
    if (selected && focus) tab.focus();
  }
  for (const panel of panels.querySelectorAll(".panel")) panel.hidden = panel.id !== `panel-${key}`;
  panels.scrollTop = 0;
}

function stepSection(step) {
  const index = state.sections.findIndex((section) => section.key === current);
  const next = (index + step + state.sections.length) % state.sections.length;
  showSection(state.sections[next].key, tablist.contains(document.activeElement));
}

tablist.addEventListener("click", (event) => {
  const tab = event.target.closest(".section-tab");
  if (tab) showSection(tab.dataset.section, true);
});
tablist.addEventListener("keydown", (event) => {
  const moves = { ArrowUp: -1, ArrowDown: 1 };
  if (event.key in moves) {
    event.preventDefault();
    stepSection(moves[event.key]);
  } else if (event.key === "Home" || event.key === "End") {
    event.preventDefault();
    showSection(state.sections[event.key === "Home" ? 0 : state.sections.length - 1].key, true);
  }
});

// What the window shows, from the settings as they are.

function render() {
  const { byField, other } = problemsByField(state.problems.problems, keys);
  for (const [key, control] of controls) {
    control.update(state.values[key]);
    control.file = (byField.get(key) ?? []).map((problem) => problemText(problem, key));
    control.showProblem();
  }
  const ligatures = controls.get("text.split-ligatures-at-cursor")?.input;
  if (ligatures) ligatures.disabled = !state.values["text.ligatures"];
  shortcuts.editor?.update(state.bindings);
  fontPreview.preview?.show({
    family: state.values["text.font-family"],
    size: state.values["text.font-size"],
    lineHeight: state.values["text.line-height"],
    ligatures: state.values["text.ligatures"],
    features: state.values["text.font-features"],
  });

  const marked = sectionsWithProblems(state.problems.problems);
  for (const tab of tablist.children) {
    const has = marked.has(tab.dataset.section);
    tab.classList.toggle("has-problem", has);
    tab.querySelector(".problem-dot").textContent = has ? "Has a problem" : "";
  }
  banner.hidden = other.length === 0;
  banner.querySelector(".file-problem-list").replaceChildren(
    ...other.map((problem) => element("li", "", otherProblemText(problem))),
  );
}

let refreshTimer = 0;

/** Reads the settings again, once for a burst of changes. */
function refresh() {
  if (refreshTimer) return;
  refreshTimer = setTimeout(async () => {
    refreshTimer = 0;
    try {
      state = await invoke("settings_state");
    } catch (error) {
      console.warn(error);
      return;
    }
    render();
  }, 30);
}

// Actions.

function showError(error) {
  console.warn(error);
}

function openFile() {
  invoke("settings_open_file").catch(showError);
}

async function restoreDefaults(section) {
  const confirmed = await confirmDialog(confirmElement, {
    title: `Restore the ${section.label} settings?`,
    message: `Every ${section.label} setting goes back to its default, and its table leaves the settings file, comments and all.`,
    confirm: "Restore Defaults",
  });
  if (confirmed) await invoke("settings_restore_defaults", { section: section.key }).catch(showError);
}

async function clearHistory() {
  const confirmed = await confirmDialog(confirmElement, {
    title: "Clear all history?",
    message:
      "Twominal forgets every command it has kept, in every tab and window. The shell’s own history files are left as they are.",
    confirm: "Clear History",
  });
  if (confirmed) invoke("command_line_history_clear").catch(showError);
}

async function exportSettings(status) {
  status.textContent = "";
  try {
    if (await invoke("settings_export")) status.textContent = "Exported.";
  } catch (error) {
    status.textContent = String(error);
  }
}

async function importSettings(status) {
  status.textContent = "";
  let chosen;
  try {
    chosen = await invoke("settings_import");
  } catch (error) {
    status.textContent = String(error);
    return;
  }
  if (!chosen) return;
  const confirmed = await confirmDialog(confirmElement, {
    title: `Replace your settings with ${chosen.name}?`,
    message: "Your settings file is replaced by this one, comments and all. Export first to keep a copy of yours.",
    confirm: "Replace",
  });
  if (!confirmed) return;
  try {
    await invoke("settings_replace", { text: chosen.text });
    status.textContent = `Imported ${chosen.name}.`;
  } catch (error) {
    status.textContent = String(error);
  }
}

/** Copies what is selected: the menu's Copy item is the app's own, not the system's. */
function copySelection() {
  const focused = document.activeElement;
  let text = "";
  if (typeof focused?.selectionStart === "number" && typeof focused.value === "string") {
    text = focused.value.slice(focused.selectionStart, focused.selectionEnd);
  } else {
    text = String(window.getSelection() ?? "");
  }
  if (text) invoke("clipboard_write_text", { text }).catch(showError);
}

/** Pastes into the field in front, for Paste off the Mac, which is the app's own menu item. */
function pasteIntoField() {
  const focused = document.activeElement;
  if (!focused?.matches?.("input, textarea")) return;
  invoke("clipboard_read_text")
    .then((text) => text && document.execCommand("insertText", false, text))
    .catch(showError);
}

const EDIT = {
  copy: copySelection,
  paste: pasteIntoField,
  "select-all": () => {
    const focused = document.activeElement;
    if (typeof focused?.select === "function") focused.select();
  },
  undo: () => document.execCommand("undo"),
  redo: () => document.execCommand("redo"),
  "close-tab": () => closeWindow(),
  "close-window": () => closeWindow(),
  "prev-tab": () => stepSection(-1),
  "next-tab": () => stepSection(1),
  "show-prev-tab": () => stepSection(-1),
  "show-next-tab": () => stepSection(1),
};

function runAction(id) {
  // ⌘1 to ⌘8 pick a section, and ⌘9 the last, as for tabs.
  const index = tabIndexFor(id);
  if (index !== null) {
    const target = state.sections.at(index);
    if (target) showSection(target.key, true);
    return;
  }
  EDIT[id]?.();
}

// Start.

buildSections();
render();
showSection(root.dataset.section ?? "general", true);

listenHere("menu-action", (event) => runAction(event.payload));
// A menu item's ⌃ or ⌥ shortcut, such as ⌃⇥ for the next section, which the menu itself never
// hears (USA-02). Not while a shortcut is recorded, which takes every key first.
addEventListener("keydown", (event) => {
  if (event.defaultPrevented || event.isComposing || document.querySelector("dialog[open]")) return;
  const id = menuKey(event, state.bindings);
  if (!id) return;
  event.preventDefault();
  invoke("menu_key", { id }).catch((error) => console.warn(error));
});
listenHere("settings-show-section", (event) => showSection(event.payload, true));
listenHere("keymap-recorded", (event) => shortcuts.editor?.recorded(event.payload));
listenAll("appearance-changed", (event) => changeAppearance(root, event.payload, document));
for (const event of ["settings-changed", "settings-problems", "keymap-changed"]) listenAll(event, refresh);
document.querySelector(".file-problems .open-file").addEventListener("click", () => openFile());
