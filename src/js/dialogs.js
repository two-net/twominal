// Dialogs: the Keyboard Shortcuts sheet (UI-06), the welcome tour (UI-07), confirmations
// before ending running programs (TERM-13), choosing another shell when the shell won't start
// (SPL-09), the Font dialog (FNT-01) and the Abbreviations dialog (SCL-52), whose content is in
// index.html. The sheet lists the effective bindings, the same ones the menu uses, so the user's
// changes appear there too.

import { checkAbbreviations } from "./abbreviations.js";
import { FONT_DEFAULTS, familyOptions, fontFromFields, formatFeatures } from "./fonts.js";
import { FLAG, drawRun } from "./terminal-view.js";

/**
 * Groups the bound shortcuts for display. Go to Tab 1–9 collapses into one row while all nine
 * keep their defaults.
 *
 * @param {{id: string, label: string, group: string, display: string|null}[]} bindings
 * @returns {{name: string, rows: {label: string, keys: string}[]}[]}
 */
export function sheetGroups(bindings) {
  const bound = bindings.filter((binding) => binding.display);
  const selectTabs = bound.filter((binding) => /^select-tab-\d$/.test(binding.id));
  const collapse = selectTabs.length === 9 && selectTabs.every((binding, i) => binding.display === `⌘${i + 1}`);

  const groups = new Map();
  for (const binding of bound) {
    let row = { label: binding.label, keys: binding.display };
    if (collapse && binding.id.startsWith("select-tab-")) {
      if (binding.id !== "select-tab-1") continue;
      row = { label: "Go to Tab 1–9", keys: "⌘1 … ⌘9" };
    }
    if (!groups.has(binding.group)) groups.set(binding.group, []);
    groups.get(binding.group).push(row);
  }
  return [...groups].map(([name, rows]) => ({ name, rows }));
}

/** Fills and opens the sheet; resolves when it closes. */
export function openShortcutsSheet(dialog, bindings) {
  const sections = sheetGroups(bindings).flatMap(({ name, rows }) => {
    const heading = document.createElement("h3");
    heading.textContent = name;
    const list = document.createElement("dl");
    for (const { label, keys } of rows) {
      const term = document.createElement("dt");
      term.textContent = label;
      const detail = document.createElement("dd");
      const kbd = document.createElement("kbd");
      kbd.textContent = keys;
      detail.append(kbd);
      list.append(term, detail);
    }
    return [heading, list];
  });
  dialog.querySelector(".shortcut-groups").replaceChildren(...sections);
  return openDialog(dialog);
}

/** Opens a modal dialog unless it is already open; resolves when it closes. */
export function openDialog(dialog) {
  if (dialog.open) return Promise.resolve();
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(), { once: true });
    dialog.showModal();
  });
}

const ENDING = { tab: "Closing the tab", window: "Closing the window", quit: "Quitting Twominal" };

/**
 * Names the running programs and says what closing will do to them (TERM-13).
 *
 * @param {string[]} programs
 * @param {"tab" | "window" | "quit"} action
 */
export function runningMessage(programs, action) {
  const names = [...new Set(programs)].map((name) => `“${name}”`);
  let list;
  if (names.length <= 1) list = names[0] ?? "A program";
  else if (names.length <= 3) list = `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
  else list = `${names.slice(0, 2).join(", ")} and ${names.length - 2} more programs`;
  const one = names.length <= 1;
  return `${list} ${one ? "is" : "are"} still running. ${ENDING[action]} will end ${one ? "it" : "them"}.`;
}

/**
 * Asks the user to confirm. Resolves true for the confirm button; Esc and Cancel resolve false.
 *
 * @param {HTMLDialogElement} dialog
 * @param {{title: string, message: string, confirm: string, cancel?: string}} text
 */
export function confirmDialog(dialog, { title, message, confirm, cancel = "Cancel" }) {
  if (dialog.open) return Promise.resolve(false);
  dialog.querySelector(".confirm-title").textContent = title;
  dialog.querySelector(".confirm-message").textContent = message;
  dialog.querySelector('button[value="confirm"]').textContent = confirm;
  dialog.querySelector('button[value="cancel"]').textContent = cancel;
  dialog.returnValue = "";
  return openDialog(dialog).then(() => dialog.returnValue === "confirm");
}

/**
 * The shells to offer, each with whether it is selected: the one set in Settings, else the
 * account's. Choosing the account's shell clears the setting, so `value` is null for it.
 *
 * @param {{shells: string[], account: string|null, current: string|null}} choices
 * @returns {{path: string, value: string|null, login: boolean, checked: boolean}[]}
 */
export function shellOptions({ shells, account, current }) {
  const selected = current && shells.includes(current) ? current : account;
  return shells.map((path) => ({
    path,
    value: path === account ? null : path,
    login: path === account,
    checked: path === selected,
  }));
}

/**
 * Asks which shell to run. Resolves the chosen value (a path, or null for the account's shell),
 * or undefined when cancelled.
 *
 * @param {HTMLDialogElement} dialog
 * @param {{shells: string[], account: string|null, current: string|null}} choices
 */
export function chooseShellDialog(dialog, choices) {
  if (dialog.open) return Promise.resolve(undefined);
  const options = shellOptions(choices);
  const items = options.map((option, index) => {
    const label = document.createElement("label");
    const radio = document.createElement("input");
    radio.type = "radio";
    radio.name = "shell";
    radio.value = String(index);
    radio.checked = option.checked;
    const path = document.createElement("span");
    path.className = "shell-path";
    path.textContent = option.path;
    label.append(radio, path);
    if (option.login) {
      const note = document.createElement("span");
      note.className = "shell-note";
      note.textContent = "Login shell";
      label.append(note);
    }
    return label;
  });
  dialog.querySelector(".shell-list").replaceChildren(...items);
  dialog.querySelector('button[value="choose"]').disabled = options.length === 0;
  dialog.returnValue = "";
  // ↩ on a shell chooses it, rather than pressing the form's first button, Cancel.
  const done = new AbortController();
  dialog.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "Enter" || event.target.name !== "shell" || event.isComposing) return;
      event.preventDefault();
      dialog.close("choose");
    },
    { signal: done.signal },
  );
  const closed = openDialog(dialog);
  dialog.querySelector('input[name="shell"]:checked')?.focus();
  return closed.then(() => {
    done.abort();
    const picked = dialog.querySelector('input[name="shell"]:checked');
    if (dialog.returnValue !== "choose" || !picked) return undefined;
    return options[Number(picked.value)].value;
  });
}

const FG = -1;
const BG = -2;
const BLUE = 4;

// What the Font dialog's preview shows, as terminal runs: ligatures, the characters Twominal
// draws itself joining across rows, bold and italic, and a Powerline prompt segment.
const FONT_PREVIEW = [
  [[0, "x != y  a => b  === <= >= && :: ->", FG, BG, 0, FG]],
  [[0, "╭──┬──╮ ╔══╗ ┏━┓ ▁▂▃▄▅▆▇█ ░▒▓", FG, BG, 0, FG]],
  [[0, "╰──┴──╯ ╚══╝ ┗━┛ █▇▆▅▄▃▂▁ ▓▒░", FG, BG, 0, FG]],
  [
    [0, "Bold", FG, BG, FLAG.BOLD, FG],
    [5, "Italic", FG, BG, FLAG.ITALIC, FG],
    [12, "Bold Italic", FG, BG, FLAG.BOLD | FLAG.ITALIC, FG],
    [24, " main ", BG, BLUE, 0, FG],
    [30, "\ue0b0", BLUE, BG, 0, FG],
  ],
];

/** Draws the Font dialog's preview with the terminal's own drawing, in cells of `cell`. */
function drawFontPreview(container, cell) {
  const rows = FONT_PREVIEW.map((runs, row) => {
    const element = document.createElement("div");
    element.className = "row";
    element.style.setProperty("--row", String(row));
    element.append(...runs.flatMap((run) => drawRun(run, cell)));
    return element;
  });
  container.replaceChildren(...rows);
}

/**
 * The Font dialog (FNT-01): family, size, line height, ligatures (FNT-04, FNT-08) and font
 * features (FNT-05). Each change goes to `apply` as it is made, so every window follows while the
 * dialog is open (FNT-12). `preview` is given a function that draws the preview for a cell size;
 * the caller calls it whenever the font has been applied. Resolves when the dialog closes.
 *
 * @param {HTMLDialogElement} dialog
 * @param {{font: typeof FONT_DEFAULTS, families: {name: string}[], apply: (font: typeof FONT_DEFAULTS) => void, preview: (draw: (cell: {width: number, height: number}) => void) => void}} options
 */
export function fontDialog(dialog, { font, families, apply, preview }) {
  if (dialog.open) return Promise.resolve();
  const form = dialog.querySelector("form");
  const field = (name) => form.elements.namedItem(name);
  const options = familyOptions(families, font.family).map(({ value, label }) => {
    const option = document.createElement("option");
    option.value = value;
    option.textContent = label;
    return option;
  });
  field("family").replaceChildren(...options);

  let current = { ...font };
  const fill = (values) => {
    field("family").value = values.family;
    field("size").value = String(values.size);
    field("lineHeight").value = String(values.lineHeight);
    field("ligatures").checked = values.ligatures;
    field("splitLigaturesAtCursor").checked = values.splitLigaturesAtCursor;
    field("splitLigaturesAtCursor").disabled = !values.ligatures;
    field("features").value = formatFeatures(values.features);
  };
  fill(current);

  // Typing a size or a feature applies once it pauses, so each keystroke doesn't refit.
  let timer = 0;
  const changed = () => {
    current = fontFromFields(
      {
        family: field("family").value,
        size: field("size").value,
        lineHeight: field("lineHeight").value,
        ligatures: field("ligatures").checked,
        splitLigaturesAtCursor: field("splitLigaturesAtCursor").checked,
        features: field("features").value,
      },
      current,
    );
    field("splitLigaturesAtCursor").disabled = !current.ligatures;
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = 0;
      apply(current);
    }, 150);
  };
  const done = new AbortController();
  form.addEventListener("input", changed, { signal: done.signal });
  form.addEventListener("change", changed, { signal: done.signal });
  dialog.querySelector('button[value="defaults"]').addEventListener(
    "click",
    () => {
      fill(FONT_DEFAULTS);
      changed();
    },
    { signal: done.signal },
  );

  preview((cell) => drawFontPreview(dialog.querySelector(".font-preview"), cell));
  const closed = openDialog(dialog);
  field("family").focus();
  return closed.then(() => {
    done.abort();
    if (!timer) return;
    clearTimeout(timer);
    apply(current);
  });
}

const BLANK_ABBREVIATION = { name: "", expansion: "", description: "", anywhere: false };

/**
 * The Abbreviations dialog (SCL-52), until the Settings window lists them (#18): each
 * abbreviation, what it expands to, a description for the completion menu, and whether it
 * expands anywhere rather than only where a command goes (SCL-50). A row goes to `apply` once it
 * is entered, as the user leaves a field, ticks Anywhere or removes a row, so a name half typed
 * never expands in any window. A row with a problem says what it is and waits. Resolves when the
 * dialog closes, with every valid row applied.
 *
 * @param {HTMLDialogElement} dialog
 * @param {{abbreviations: typeof BLANK_ABBREVIATION[], apply: (abbreviations: typeof BLANK_ABBREVIATION[]) => void}} options
 */
export function abbreviationsDialog(dialog, { abbreviations, apply }) {
  if (dialog.open) return Promise.resolve();
  const list = dialog.querySelector(".abbreviation-list");
  const rows = () => [...list.querySelectorAll(".abbreviation-row")];
  let applied = JSON.stringify(abbreviations);
  let problems = 0;

  const textField = (name, label, value) => {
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
  };
  const addRow = (abbreviation) => {
    const row = document.createElement("div");
    row.className = "abbreviation-row";
    const name = textField("name", "Abbreviation", abbreviation.name);
    const expansion = textField("expansion", "Expands to", abbreviation.expansion);
    const description = textField("description", "Description", abbreviation.description);
    const anywhere = document.createElement("input");
    anywhere.type = "checkbox";
    anywhere.name = "anywhere";
    anywhere.checked = abbreviation.anywhere;
    anywhere.setAttribute("aria-label", "Expands anywhere, not only where a command goes");
    anywhere.title = "Expands anywhere, not only where a command goes";
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "remove";
    remove.textContent = "−";
    remove.setAttribute("aria-label", "Remove");
    remove.title = "Remove";
    const problem = document.createElement("p");
    problem.className = "abbreviation-problem";
    problem.id = `abbreviation-problem-${++problems}`;
    problem.hidden = true;
    for (const field of [name, expansion]) field.setAttribute("aria-describedby", problem.id);
    row.append(name, expansion, description, anywhere, remove, problem);
    list.append(row);
    return row;
  };
  const showEmpty = () => {
    const empty = rows().length === 0;
    dialog.querySelector(".abbreviation-empty").hidden = !empty;
    dialog.querySelector(".abbreviation-head").hidden = empty;
  };
  const read = (row) => ({
    name: row.querySelector('[name="name"]').value,
    expansion: row.querySelector('[name="expansion"]').value,
    description: row.querySelector('[name="description"]').value,
    anywhere: row.querySelector('[name="anywhere"]').checked,
  });
  const commit = () => {
    const found = checkAbbreviations(rows().map(read));
    rows().forEach((row, index) => {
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
    if (json === applied) return;
    applied = json;
    apply(found.valid);
  };

  list.replaceChildren();
  for (const abbreviation of abbreviations) addRow({ ...BLANK_ABBREVIATION, ...abbreviation });
  showEmpty();

  const done = new AbortController();
  const form = dialog.querySelector("form");
  form.addEventListener("change", commit, { signal: done.signal });
  list.addEventListener(
    "click",
    (event) => {
      const row = event.target.closest(".remove")?.closest(".abbreviation-row");
      if (!row) return;
      const next = row.nextElementSibling ?? row.previousElementSibling;
      row.remove();
      showEmpty();
      commit();
      (next?.querySelector('[name="name"]') ?? dialog.querySelector('button[value="add"]')).focus();
    },
    { signal: done.signal },
  );
  dialog.querySelector('button[value="add"]').addEventListener(
    "click",
    () => {
      const row = addRow(BLANK_ABBREVIATION);
      showEmpty();
      row.querySelector('[name="name"]').focus();
    },
    { signal: done.signal },
  );

  const closed = openDialog(dialog);
  (list.querySelector('[name="name"]') ?? dialog.querySelector('button[value="add"]')).focus();
  return closed.then(() => {
    done.abort();
    commit();
  });
}
