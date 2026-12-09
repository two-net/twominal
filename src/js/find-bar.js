// Find (TERM-10): a bar over the terminal that searches the active tab's scrollback. The
// session does the searching and highlighting; the bar holds the query and shows where it stands.

import { perf } from "./perf.js";

/**
 * The bar's count: "3 of 17", "No results", "Searching…" or "12 matches…" while a long
 * scrollback is counted, or nothing while the query is empty.
 *
 * @param {{index: number|null, count: number, capped: boolean, counting?: boolean} | null} status
 * @param {string} query
 */
export function statusText(status, query) {
  if (!query || !status) return "";
  // A long scrollback is counted a little at a time (PERF-09): what is found so far.
  if (status.counting && status.count === 0) return "Searching…";
  if (status.count === 0) return "No results";
  const count = status.count.toLocaleString("en-US") + (status.capped ? "+" : "");
  if (status.counting) return `${count} ${status.count === 1 ? "match" : "matches"}…`;
  return status.index ? `${status.index} of ${count}` : `${count} matches`;
}

/**
 * Which way a key in the search field moves: ↩ goes up to older output, ⇧↩ down to newer.
 * Returns "up", "down", "close", or null for keys the field keeps.
 */
export function fieldKeyAction({ key, shiftKey, isComposing }) {
  if (isComposing) return null;
  if (key === "Enter") return shiftKey ? "down" : "up";
  if (key === "Escape") return "close";
  return null;
}

const SEARCH_DELAY = 100;

export class FindBar {
  /**
   * @param {{
   *   search(query: string, caseSensitive: boolean): Promise<object|null>,
   *   step(up: boolean): Promise<object|null>,
   *   show(element: HTMLElement): void,
   *   hide(element: HTMLElement): void,
   *   closed(): void,
   * }} handlers
   */
  constructor(handlers) {
    this.handlers = handlers;
    this.query = "";
    this.caseSensitive = false;
    this.isOpen = false;
    this.status = null;
    this.timer = 0;
    /** When the query was last typed, for timing the results (PERF-09). */
    this.typedAt = null;
    // When the query whose first results are still to come was typed, for the recorder.
    this.awaitingSince = null;

    this.element = document.createElement("div");
    this.element.className = "find-bar";
    this.element.setAttribute("role", "search");

    this.field = document.createElement("input");
    this.field.type = "text";
    this.field.placeholder = "Find";
    this.field.setAttribute("aria-label", "Find in terminal");
    for (const attribute of ["autocapitalize", "autocomplete", "autocorrect"]) this.field.setAttribute(attribute, "off");
    this.field.spellcheck = false;

    this.count = document.createElement("span");
    this.count.className = "find-count";
    this.count.setAttribute("aria-live", "polite");

    this.caseButton = this.button("Aa", "Match case", () => this.toggleCase());
    this.caseButton.classList.add("find-case");
    this.caseButton.setAttribute("aria-pressed", "false");
    const up = this.button("↑", "Previous match (older)", () => this.step(true));
    const down = this.button("↓", "Next match (newer)", () => this.step(false));
    const close = this.button("×", "Close", () => this.close());

    this.element.append(this.field, this.count, this.caseButton, up, down, close);
    this.field.addEventListener("input", () => {
      this.typedAt = performance.now();
      this.scheduleSearch();
    });
    this.field.addEventListener("keydown", (event) => {
      const action = fieldKeyAction(event);
      if (!action) return;
      event.preventDefault();
      if (action === "close") this.close();
      else this.step(action === "up");
    });
  }

  button(label, title, onClick) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.title = title;
    button.setAttribute("aria-label", title);
    // Keep the focus in the field.
    button.addEventListener("mousedown", (event) => event.preventDefault());
    button.addEventListener("click", onClick);
    return button;
  }

  /** Opens the bar, or focuses it again, with the last query selected. */
  open() {
    if (!this.isOpen) {
      this.isOpen = true;
      this.field.value = this.query;
      this.handlers.show(this.element);
      if (this.query) this.search();
    }
    this.field.focus();
    this.field.select();
  }

  close() {
    if (!this.isOpen) return;
    clearTimeout(this.timer);
    this.isOpen = false;
    this.status = null;
    this.handlers.hide(this.element);
    this.handlers.closed();
  }

  hasFocus() {
    return this.element.contains(document.activeElement);
  }

  toggleCase() {
    this.caseSensitive = !this.caseSensitive;
    this.caseButton.setAttribute("aria-pressed", String(this.caseSensitive));
    this.search();
  }

  scheduleSearch() {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.search(), SEARCH_DELAY);
  }

  /** Searches the active tab again, e.g. after typing or switching tabs. */
  async search() {
    clearTimeout(this.timer);
    this.query = this.field.value;
    const query = this.query;
    const typedAt = this.typedAt;
    this.typedAt = null;
    const status = await this.handlers.search(query, this.caseSensitive);
    if (query !== this.query) return;
    // The first results may come with a later frame, while the count goes on (PERF-09).
    this.awaitingSince = query ? typedAt : null;
    this.setStatus(status);
  }

  /** Moves to the match above (older) or below (newer). Opens the bar if it is closed. */
  async step(up) {
    if (!this.isOpen) this.open();
    if (this.field.value !== this.query) await this.search();
    if (!this.query) return;
    this.setStatus(await this.handlers.step(up));
  }

  setStatus(status) {
    this.status = status;
    this.count.textContent = statusText(status, this.query);
    const none = Boolean(this.query && status && status.count === 0 && !status.counting);
    this.element.classList.toggle("no-results", none);
    if (this.awaitingSince !== null && status && (status.count > 0 || !status.counting)) {
      perf.replied("find", this.awaitingSince);
      this.awaitingSince = null;
    }
  }
}
