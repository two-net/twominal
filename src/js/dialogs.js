// Dialogs: the Keyboard Shortcuts sheet (UI-06), the welcome tour (UI-07), confirmations
// before ending running programs (TERM-13) and choosing another shell when the shell won't start
// (SPL-09), whose content is in index.html. The sheet lists the effective bindings, the same ones
// the menu uses, so the user's changes in Settings appear there too (SET-05).

/**
 * Groups the bound shortcuts for display. Go to Tab 1–8 and Go to Last Tab collapse into one row
 * while all nine keep their defaults.
 *
 * @param {{id: string, label: string, group: string, display: string|null}[]} bindings
 * @returns {{name: string, rows: {label: string, keys: string}[]}[]}
 */
export function sheetGroups(bindings) {
  const bound = bindings.filter((binding) => binding.display);
  const selectTabs = bound.filter((binding) => /^select-tab-\d$/.test(binding.id));
  // The default keys before the digit: ⌘ on a Mac, Alt+ elsewhere.
  const held = selectTabs[0]?.display.slice(0, -1);
  const collapse =
    ["⌘", "Alt+"].includes(held) && selectTabs.length === 9 && selectTabs.every((binding, i) => binding.display === `${held}${i + 1}`);

  const groups = new Map();
  for (const binding of bound) {
    let row = { label: binding.label, keys: binding.display };
    if (collapse && binding.id.startsWith("select-tab-")) {
      if (binding.id !== "select-tab-1") continue;
      row = { label: "Go to Tab 1–8, or the Last Tab", keys: `${held}1 … ${held}9` };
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
 * Asks before `lines` pasted lines go to a program that would take each as typed, and run it,
 * because it never asked for bracketed paste (SEC-04).
 *
 * @param {number} lines
 */
export function pasteQuestion(lines) {
  const one = lines === 1;
  return {
    title: one ? "Paste 1 line?" : `Paste ${lines} lines?`,
    message: `The program in this tab isn’t expecting a paste, so it will take ${one ? "the line" : "each line"} as if you typed it and pressed Return.`,
    confirm: "Paste",
  };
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
