// Notes and listings under the command line, which stays as it is: what ⌥W says the command at
// the cursor is (SCL-64), and what ⌥L finds in the directory at the cursor, in columns as the
// completion menu lays out its candidates (SCL-65). A note also says why ⌥H, ⌥E and the like did
// nothing. It shows as an overlay below the line (UI-04), where the completion menu and history
// search go, and the next key, a click or a new prompt closes it.
//
// The layout is plain data and pure functions, tested without a window.

import { fitText, layoutMenu, textWidth } from "./completion-menu.js";

/** Cells of padding on either side, as the completion menu has. */
const PADDING = 1;

/**
 * A one-line note: `name`, then `text` beside it in the muted colour. Either may be empty.
 *
 * @returns {{note: {name: string, text: string}}}
 */
export function notePanel(name, text = "") {
  return { note: { name, text } };
}

/**
 * What ⌥L found: `dir`, shortened as the page shows paths, and its entries as the backend lists
 * them, `{name, kind, symlink, executable}`. Directories end in `/`, as they complete.
 *
 * @param {{dir: string, entries: Array<{name: string, kind: string}>, truncated: boolean}} listing
 */
export function listingPanel({ dir, entries, truncated }) {
  const items = entries.map((entry) => {
    const directory = entry.kind === "dir";
    return { display: directory ? `${entry.name}/` : entry.name, kind: directory ? "directory" : "file" };
  });
  return { listing: { dir, items, truncated } };
}

/**
 * Lays out `panel` on a grid `cols` cells wide, a listing with at most `maxRows` rows of entries
 * below its directory's name.
 *
 * @returns {{note?: {name: string, text: string}, title?: string, items?: object[], menu?: object, more?: string, height: number}}
 *   A note's parts cut to fit; or a listing's title, its entries and their layout by
 *   `layoutMenu`, and the line under them saying what is not shown, if anything; `height` counts
 *   the panel's rows.
 */
export function layoutPanel(panel, { cols, maxRows }) {
  const room = Math.max(1, cols - 2 * PADDING);
  if (panel.note) {
    const name = fitText(panel.note.name, room);
    const gap = name && panel.note.text ? 2 : 0;
    const text = fitText(panel.note.text, Math.max(0, room - textWidth(name) - gap));
    return { note: { name, text }, height: 1 };
  }
  const { dir, items, truncated } = panel.listing;
  const menu = layoutMenu({ items, selected: 0, total: items.length, top: 0 }, { cols, maxRows });
  const more = listingMore(menu.more, truncated, items.length);
  // `layoutMenu` counts its own line for what is not shown; this panel words it.
  const rows = items.length ? menu.rows.length : 0;
  return { title: fitText(dir, room), items, menu, more, height: 1 + rows + (more ? 1 : 0) };
}

/** The line under a listing: how many entries are not shown, or that it is empty. */
function listingMore(hidden, truncated, count) {
  if (!count) return truncated ? "Nothing could be read" : "Empty";
  if (truncated) return hidden ? `and ${hidden.toLocaleString("en-US")} more, and others` : "and others";
  return hidden ? `and ${hidden.toLocaleString("en-US")} more` : "";
}

/** The panel's element. A click on it closes it; the mouse never takes the keyboard away. */
export class InfoPanelView {
  /**
   * @param {Document} document
   * @param {{ close: () => void }} actions
   */
  constructor(document, { close }) {
    this.document = document;
    /** Whose panel shows, as its owner says. */
    this.owner = null;
    this.element = document.createElement("div");
    this.element.className = "info-panel";
    this.element.setAttribute("role", "status");
    this.element.addEventListener("mousedown", (event) => {
      event.preventDefault();
      close();
    });
  }

  /** Draws the panel as `layout` lays it out. */
  render(layout) {
    const doc = this.document;
    const element = this.element;
    element.replaceChildren();
    const span = (className, text) => {
      const part = doc.createElement("span");
      part.className = className;
      part.textContent = text;
      return part;
    };
    const line = (className, ...parts) => {
      const row = doc.createElement("div");
      row.className = className;
      row.append(...parts.filter((part) => part.textContent));
      element.append(row);
      return row;
    };
    if (layout.note) {
      element.style.setProperty("--columns", 1);
      line("info-line", span("info-name", layout.note.name), span("info-text", layout.note.text));
      return;
    }
    const { menu } = layout;
    element.style.setProperty("--column", menu.width);
    element.style.setProperty("--name", menu.nameWidth);
    element.style.setProperty("--columns", menu.columns);
    line("info-line", span("info-name", layout.title));
    for (const cells of menu.rows) {
      const row = doc.createElement("div");
      row.className = "completion-row";
      for (const cell of cells) {
        const item = doc.createElement("div");
        item.className = `completion-item kind-${layout.items[cell.index].kind}`;
        item.append(span("completion-name", cell.name));
        row.append(item);
      }
      element.append(row);
    }
    if (layout.more) line("info-line", span("info-text", layout.more));
  }
}
