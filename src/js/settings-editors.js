// The Settings window's editors that are more than one field: the abbreviations list (SCL-52),
// the shortcuts list with its recorder (SET-05), and the font preview (FNT-01).

import { checkAbbreviations } from "./abbreviations.js";
import { FLAG } from "./cells.js";
import { featureSettings, fontStack, loadFont } from "./fonts.js";
import { acceleratorFromEvent, modifierGlyphs, shortcutGroups } from "./settings-form.js";
import { MAC } from "./ipc.js";
import { drawRun, measureCell } from "./terminal-view.js";

/** A text field that the system doesn't correct or complete. */
function plainField(name, label, value) {
  const field = document.createElement("input");
  field.type = "text";
  field.name = name;
  field.value = value;
  field.setAttribute("aria-label", label);
  for (const [attribute, setting] of [
    ["autocapitalize", "off"],
    ["autocomplete", "off"],
    ["autocorrect", "off"],
    ["spellcheck", "false"],
  ]) {
    field.setAttribute(attribute, setting);
  }
  return field;
}

function button(text, className, label = text) {
  const element = document.createElement("button");
  element.type = "button";
  element.className = className;
  element.textContent = text;
  if (label !== text) element.setAttribute("aria-label", label);
  element.title = label;
  return element;
}

const BLANK_ABBREVIATION = { name: "", expansion: "", description: "", anywhere: false };

/**
 * The abbreviations (SCL-52): each abbreviation, what it expands to, a description for the
 * completion menu, and whether it expands anywhere rather than only where a command goes
 * (SCL-50). A row goes to `apply` once it is entered, as the user leaves a field, ticks Anywhere
 * or removes a row, so a name half typed never expands in any window. A row with a problem says
 * what it is and waits.
 */
export class AbbreviationsEditor {
  /**
   * @param {HTMLElement} container
   * @param {(abbreviations: typeof BLANK_ABBREVIATION[]) => void} apply
   */
  constructor(container, apply) {
    this.apply = apply;
    this.applied = "[]";
    this.problems = 0;
    this.element = document.createElement("div");
    this.element.className = "abbreviation-form";
    this.head = document.createElement("div");
    this.head.className = "abbreviation-head";
    this.head.setAttribute("aria-hidden", "true");
    for (const text of ["Abbreviation", "Expands to", "Description", "Anywhere"]) {
      const span = document.createElement("span");
      span.textContent = text;
      this.head.append(span);
    }
    this.list = document.createElement("div");
    this.list.className = "abbreviation-list";
    this.empty = document.createElement("p");
    this.empty.className = "abbreviation-empty";
    this.empty.innerHTML = "None yet. Add one, such as <code>gco</code> for <code>git checkout</code>.";
    this.add = button("Add Abbreviation", "secondary");
    const actions = document.createElement("div");
    actions.className = "row-actions";
    actions.append(this.add);
    this.element.append(this.head, this.list, this.empty, actions);
    container.append(this.element);
    this.showEmpty();

    this.element.addEventListener("change", () => this.commit());
    this.list.addEventListener("click", (event) => {
      const row = event.target.closest(".remove")?.closest(".abbreviation-row");
      if (!row) return;
      const next = row.nextElementSibling ?? row.previousElementSibling;
      row.remove();
      this.showEmpty();
      this.commit();
      (next?.querySelector('[name="name"]') ?? this.add).focus();
    });
    this.add.addEventListener("click", () => {
      const row = this.addRow(BLANK_ABBREVIATION);
      this.showEmpty();
      row.querySelector('[name="name"]').focus();
    });
  }

  rows() {
    return [...this.list.querySelectorAll(".abbreviation-row")];
  }

  /** Shows `abbreviations` unless the user is editing the list, whose rows then stay as typed. */
  update(abbreviations) {
    const json = JSON.stringify(abbreviations);
    if (json === this.applied || this.element.contains(document.activeElement)) return;
    this.applied = json;
    this.list.replaceChildren();
    for (const abbreviation of abbreviations) this.addRow({ ...BLANK_ABBREVIATION, ...abbreviation });
    this.showEmpty();
  }

  addRow(abbreviation) {
    const row = document.createElement("div");
    row.className = "abbreviation-row";
    const name = plainField("name", "Abbreviation", abbreviation.name);
    const expansion = plainField("expansion", "Expands to", abbreviation.expansion);
    const description = plainField("description", "Description", abbreviation.description);
    description.setAttribute("autocorrect", "on");
    description.setAttribute("spellcheck", "true");
    const anywhere = document.createElement("input");
    anywhere.type = "checkbox";
    anywhere.name = "anywhere";
    anywhere.checked = abbreviation.anywhere;
    anywhere.setAttribute("aria-label", "Expands anywhere, not only where a command goes");
    anywhere.title = "Expands anywhere, not only where a command goes";
    const remove = button("−", "remove", "Remove");
    const problem = document.createElement("p");
    problem.className = "abbreviation-problem";
    problem.id = `abbreviation-problem-${++this.problems}`;
    problem.hidden = true;
    for (const field of [name, expansion]) field.setAttribute("aria-describedby", problem.id);
    row.append(name, expansion, description, anywhere, remove, problem);
    this.list.append(row);
    return row;
  }

  showEmpty() {
    const empty = this.rows().length === 0;
    this.empty.hidden = !empty;
    this.head.hidden = empty;
  }

  commit() {
    const read = (row) => ({
      name: row.querySelector('[name="name"]').value,
      expansion: row.querySelector('[name="expansion"]').value,
      description: row.querySelector('[name="description"]').value,
      anywhere: row.querySelector('[name="anywhere"]').checked,
    });
    const found = checkAbbreviations(this.rows().map(read));
    this.rows().forEach((row, index) => {
      const problem = found.problems.get(index);
      const message = row.querySelector(".abbreviation-problem");
      message.hidden = !problem;
      message.textContent = problem?.message ?? "";
      for (const name of ["name", "expansion"]) {
        const field = row.querySelector(`[name="${name}"]`);
        if (problem?.field === name) field.setAttribute("aria-invalid", "true");
        else field.removeAttribute("aria-invalid");
      }
    });
    const json = JSON.stringify(found.valid);
    if (json === this.applied) return;
    this.applied = json;
    this.apply(found.valid);
  }
}

/**
 * The shortcuts (SET-05), grouped as in the menu. Each of the menu's own items has its key, a
 * button to record a new one, Reset when it was changed and Remove when it has one. While a key
 * is recorded, a key the menu has comes here from the menu instead of running its action, and
 * any other key from the page; Esc stops, ⌫ removes the shortcut and ⇥ moves on. A key another
 * item has is offered to take over from it.
 */
export class ShortcutsEditor {
  /**
   * @param {HTMLElement} container
   * @param {{bind: (id: string, accelerator: string|null, replace: boolean) => Promise<void>, recording: (on: boolean) => void}} actions
   */
  constructor(container, { bind, recording }) {
    this.bind = bind;
    this.setRecording = recording;
    this.bindings = [];
    /** The id being recorded, or null. */
    this.recording = null;
    /** What each row says, by id, until the bindings next change. */
    this.messages = new Map();
    this.element = document.createElement("div");
    this.element.className = "shortcut-editor";
    container.append(this.element);

    this.element.addEventListener("click", (event) => {
      const row = event.target.closest(".shortcut-row");
      if (!row) return;
      const id = row.dataset.id;
      if (event.target.closest(".shortcut-key")) {
        if (this.recording === id) this.stop();
        else this.start(id);
      } else if (event.target.closest(".shortcut-reset")) this.submit(id, null);
      else if (event.target.closest(".shortcut-remove")) this.submit(id, "");
      else if (event.target.closest(".shortcut-replace")) {
        const { accelerator } = this.messages.get(id) ?? {};
        if (accelerator !== undefined) this.submit(id, accelerator, true);
      }
    });
    // Focus leaving the key being recorded stops it, once focus has landed: the list is drawn
    // again, and the new focus stays where it went.
    this.element.addEventListener("focusout", (event) => {
      if (!this.recording || !event.target.closest(".shortcut-key")) return;
      setTimeout(() => {
        if (document.activeElement !== this.keyButton(this.recording)) this.stop();
      });
    });
    window.addEventListener("blur", () => this.stop());
    window.addEventListener("keydown", (event) => this.key(event), { capture: true });
    window.addEventListener("keyup", (event) => this.showHeld(event), { capture: true });
  }

  /** Lists `bindings`, unless a key is being recorded: they wait until it is. */
  update(bindings) {
    this.bindings = bindings;
    this.messages.clear();
    if (!this.recording) this.render();
  }

  render() {
    // Focus stays on the same button of the same row.
    const focused = this.element.contains(document.activeElement) ? document.activeElement : null;
    const refocus = focused?.closest(".shortcut-row")?.dataset.id;
    const part = ["shortcut-key", "shortcut-reset", "shortcut-remove"].find((name) =>
      focused?.classList.contains(name),
    );
    const sections = shortcutGroups(this.bindings).map(({ name, rows }) => {
      const section = document.createElement("section");
      section.className = "shortcut-group";
      const heading = document.createElement("h3");
      heading.textContent = name;
      section.append(heading, ...rows.map((row) => this.row(row)));
      return section;
    });
    this.element.replaceChildren(...sections);
    if (!refocus) return;
    const row = this.keyButton(refocus)?.closest(".shortcut-row");
    const target = row?.querySelector(`.${part ?? "shortcut-key"}`);
    (target && !target.hidden ? target : row?.querySelector(".shortcut-key"))?.focus();
  }

  row({ id, label, display, defaultDisplay, customized, editable }) {
    const row = document.createElement("div");
    row.className = "shortcut-row";
    row.dataset.id = id;
    const name = document.createElement("span");
    name.className = "shortcut-label";
    name.textContent = label;
    row.append(name);
    if (!editable) {
      const keys = document.createElement("kbd");
      keys.textContent = display;
      keys.title = "Can’t be changed";
      row.append(keys);
      return row;
    }
    const key = button(display ?? "None", "shortcut-key", `${label}: ${display ?? "no shortcut"}. Record a new one`);
    if (!display) key.classList.add("unset");
    const reset = button("Reset", "shortcut-reset", `Reset to ${defaultDisplay ?? "no shortcut"}`);
    reset.hidden = !customized;
    const remove = button("×", "shortcut-remove", "Remove shortcut");
    remove.hidden = !display;
    row.append(key, reset, remove);
    const message = this.messages.get(id);
    if (message) row.append(this.messageElement(message));
    return row;
  }

  messageElement({ text, accelerator }) {
    const message = document.createElement("p");
    message.className = "shortcut-problem";
    message.setAttribute("role", "alert");
    message.textContent = text;
    if (accelerator !== undefined) {
      message.append(" ", button("Use It Here", "shortcut-replace link", "Use it here instead"));
    }
    return message;
  }

  keyButton(id) {
    return this.element.querySelector(`.shortcut-row[data-id="${CSS.escape(id)}"] .shortcut-key`);
  }

  /** Says `text` under the row of `id`; `accelerator`, when given, can take its key over. */
  say(id, text, accelerator) {
    this.messages.set(id, { text, accelerator });
    const row = this.keyButton(id)?.closest(".shortcut-row");
    row?.querySelector(".shortcut-problem")?.remove();
    row?.append(this.messageElement({ text, accelerator }));
  }

  start(id) {
    this.stop();
    const key = this.keyButton(id);
    if (!key) return;
    this.recording = id;
    this.messages.delete(id);
    key.closest(".shortcut-row").querySelector(".shortcut-problem")?.remove();
    key.classList.add("recording");
    key.textContent = "Type a shortcut";
    key.setAttribute("aria-pressed", "true");
    key.focus();
    this.setRecording(true);
  }

  stop() {
    if (!this.recording) return;
    this.recording = null;
    this.setRecording(false);
    this.render();
  }

  showHeld(event) {
    if (!this.recording) return;
    const key = this.keyButton(this.recording);
    if (key) key.textContent = modifierGlyphs(event) || "Type a shortcut";
  }

  key(event) {
    const id = this.recording;
    if (!id || event.isComposing) return;
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
    // ⇥ moves on, as it does everywhere.
    if (plain && event.key === "Tab") {
      this.stop();
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (plain && event.code === "Escape") {
      this.stop();
      return;
    }
    if (plain && (event.code === "Backspace" || event.code === "Delete")) {
      this.stop();
      this.submit(id, "");
      return;
    }
    const chord = acceleratorFromEvent(event);
    if (!chord) {
      this.showHeld(event);
      return;
    }
    if (!chord.bindable) {
      this.say(id, `${chord.display} would type in the terminal. Hold ${MAC ? "⌘, ⌃ or ⌥" : "Ctrl or Alt"} with it.`);
      return;
    }
    this.stop();
    this.submit(id, chord.accelerator);
  }

  /**
   * A key the menu has, pressed while recording: the menu sends it here as its accelerator rather
   * than running its action.
   */
  recorded(accelerator) {
    const id = this.recording;
    if (!id) return;
    this.stop();
    this.submit(id, accelerator);
  }

  /** Binds `id` to `accelerator` (null for its default, "" for none), or says why it can't. */
  async submit(id, accelerator, replace = false) {
    try {
      await this.bind(id, accelerator, replace);
      this.messages.delete(id);
    } catch (error) {
      const message = typeof error === "string" ? error : (error?.message ?? String(error));
      if (error?.conflict?.kind === "custom") this.say(id, message, accelerator);
      else this.say(id, message);
    }
  }
}

const FG = -1;
const BG = -2;
const BLUE = 4;

// What the font preview shows, as terminal runs: ligatures, the characters Twominal draws itself
// joining across rows, bold and italic, and a Powerline prompt segment.
const FONT_PREVIEW = [
  [[0, "x != y  a => b  === <= >= && :: ->", FG, BG, 0, FG]],
  [[0, "╭──┬──╮ ╔══╗ ┏━┓ ▁▂▃▄▅▆▇█ ░▒▓", FG, BG, 0, FG]],
  [[0, "╰──┴──╯ ╚══╝ ┗━┛ █▇▆▅▄▃▂▁ ▓▒░", FG, BG, 0, FG]],
  [
    [0, "Bold", FG, BG, FLAG.BOLD, FG],
    [5, "Italic", FG, BG, FLAG.ITALIC, FG],
    [12, "Bold Italic", FG, BG, FLAG.BOLD | FLAG.ITALIC, FG],
    [24, " main ", BG, BLUE, 0, FG],
    [30, "", BLUE, BG, 0, FG],
  ],
];

/**
 * The Text section's preview (FNT-01): the font as the settings have it, drawn with the
 * terminal's own drawing, so it shows what every window shows.
 */
export class FontPreview {
  constructor(container) {
    this.element = document.createElement("div");
    this.element.className = "font-preview";
    this.element.setAttribute("aria-hidden", "true");
    container.append(this.element);
    this.sequence = 0;
  }

  /** Draws the preview in `font`: family, size, line height, ligatures and features. */
  async show({ family, size, lineHeight, ligatures, features }) {
    const sequence = ++this.sequence;
    const root = document.documentElement;
    const stack = fontStack(family);
    root.style.setProperty("--term-font", stack);
    root.style.setProperty("--term-font-size", `${size}px`);
    root.style.setProperty("--term-line-height", String(lineHeight));
    root.style.setProperty("--term-font-features", featureSettings(features));
    root.dataset.ligatures = ligatures ? "on" : "off";
    await loadFont(document.fonts, stack, size);
    if (sequence !== this.sequence) return;
    // Measured in the body, which is laid out even while the Text section is hidden.
    const cell = measureCell(document.body);
    const rows = FONT_PREVIEW.map((runs, row) => {
      const element = document.createElement("div");
      element.className = "row";
      element.style.setProperty("--row", String(row));
      element.append(...runs.flatMap((run) => drawRun(run, cell)));
      return element;
    });
    this.element.replaceChildren(...rows);
  }
}
