// The notice that the settings file has invalid settings (SET-03, AT-17): every window shows it
// at the top right, naming each setting, until the file is fixed or the user dismisses it. It
// never takes focus from the terminal or asks for anything, so typing goes on (UI-04).

/** How many problems the notice names before it says how many more there are. */
const SHOWN = 3;

/**
 * What the notice says about the settings file's problems: a title, the problems by key with
 * what is wrong, a note on what Twominal does meanwhile, and the section to open Settings at.
 * Null when there are none.
 *
 * @param {{key: string, message: string}[]} problems
 * @returns {{title: string, lines: string[], note: string|null, section: string|null} | null}
 */
export function problemsNotice(problems) {
  if (!problems?.length) return null;
  const file = problems.find((problem) => !problem.key);
  if (file) {
    return { title: "The settings file can’t be read", lines: [file.message], note: null, section: null };
  }
  const count = problems.length;
  const lines = problems.slice(0, SHOWN).map((problem) => `${problem.key} ${problem.message}`);
  if (count > SHOWN) lines.push(`and ${count - SHOWN} more`);
  return {
    title: count === 1 ? "A setting isn’t valid" : `${count} settings aren’t valid`,
    lines,
    note:
      count === 1
        ? "Twominal uses its default until it’s fixed."
        : "Twominal uses their defaults until they’re fixed.",
    section: problems[0].key.split(".")[0],
  };
}

/** The notice in a window. */
export class SettingsNotice {
  /**
   * @param {HTMLElement} element the notice, with its title, list, note and buttons
   * @param {{openSettings: (section: string|null) => void, openFile: () => void, dismiss: () => void}} actions
   */
  constructor(element, { openSettings, openFile, dismiss }) {
    this.element = element;
    this.section = null;
    // A click doesn't move focus from the terminal.
    element.addEventListener("mousedown", (event) => event.preventDefault());
    element.querySelector(".notice-settings").addEventListener("click", () => openSettings(this.section));
    element.querySelector(".notice-file").addEventListener("click", () => openFile());
    element.querySelector(".notice-close").addEventListener("click", () => dismiss());
  }

  /**
   * Shows the problems, or hides the notice when there are none or the user dismissed them.
   *
   * @param {{problems: {key: string, message: string}[], dismissed: boolean}} state
   */
  show(state) {
    const notice = state?.dismissed ? null : problemsNotice(state?.problems);
    this.element.hidden = !notice;
    if (!notice) return;
    this.section = notice.section;
    this.element.querySelector(".notice-title").textContent = notice.title;
    const items = notice.lines.map((line) => {
      const item = document.createElement("li");
      item.textContent = line;
      return item;
    });
    this.element.querySelector(".notice-lines").replaceChildren(...items);
    const note = this.element.querySelector(".notice-note");
    note.hidden = !notice.note;
    note.textContent = notice.note ?? "";
    // A file that can't be read is fixed in the file; Settings can't show what is wrong.
    this.element.querySelector(".notice-settings").hidden = !notice.section;
  }
}
