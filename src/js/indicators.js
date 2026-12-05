// Mode indicators (UI-05): copy mode, Vim mode, private mode, and the smart command line being
// off or unavailable. Each feature reports its state per tab; nothing shows until one does.

const VIM_MODES = { normal: "Normal", insert: "Insert", visual: "Visual", replace: "Replace" };
const SCL_STATES = { off: "Smart command line off", unavailable: "Plain terminal" };
const COPY_MODES = { chars: "Visual", line: "Visual Line", block: "Visual Block" };

/**
 * The indicators to show for a tab's state, in display order. In copy mode (VIM-10) the keys
 * don't reach the command line, so its Vim mode doesn't show; the search being typed, or the
 * session's note, shows beside copy mode's own, as typed.
 *
 * @param {{copy?: {visual?: string|null, prompt?: string|null, message?: string|null}|null,
 *   vimMode?: string|null, private?: boolean, scl?: string|null}} state
 */
export function indicatorItems(state = {}) {
  const items = [];
  const copy = state.copy;
  if (copy) {
    items.push({ key: "copy", label: COPY_MODES[copy.visual] ?? "Copy" });
    const text = copy.prompt ?? copy.message;
    if (text) items.push({ key: "copy-text", label: text });
  } else if (state.vimMode && VIM_MODES[state.vimMode]) {
    items.push({ key: "vim", label: VIM_MODES[state.vimMode] });
  }
  if (state.private) items.push({ key: "private", label: "Private" });
  if (state.scl && SCL_STATES[state.scl]) items.push({ key: "scl", label: SCL_STATES[state.scl] });
  return items;
}

/** Renders the active tab's indicators as a corner overlay. */
export class Indicators {
  /** @param {import("./overlays.js").OverlayHost} host */
  constructor(host) {
    this.host = host;
    this.element = document.createElement("div");
    this.element.className = "indicators";
    this.element.setAttribute("role", "status");
  }

  render(state) {
    const items = indicatorItems(state);
    if (items.length === 0) {
      this.host.hide("indicators");
      return;
    }
    this.element.replaceChildren(
      ...items.map(({ key, label }) => {
        const pill = document.createElement("span");
        pill.className = `indicator indicator-${key}`;
        pill.textContent = label;
        return pill;
      }),
    );
    if (!this.host.has("indicators")) this.host.show("indicators", this.element, { anchor: "corner" });
  }
}
