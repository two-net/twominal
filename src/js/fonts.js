// The terminal's font (FNT-01): what the Font setting asks for, turned into CSS. Settings and
// Theme owns the setting (ARC-06); every window applies it when it changes (FNT-12).

/** The font bundled with the app (FNT-02); every window can always load it. */
export const BUNDLED_FONT = "Cascadia Code";

/** Font sizes in points (USA-06), and the default, as in settings.rs. */
export const FONT_SIZE = { MIN: 8, MAX: 72, DEFAULT: 13 };

/** Line heights users may choose, as in settings.rs. */
export const LINE_HEIGHT = { MIN: 1, MAX: 2, STEP: 0.05 };

/** The Font setting's defaults (Appendix C), as in settings.rs. */
export const FONT_DEFAULTS = Object.freeze({
  family: BUNDLED_FONT,
  size: FONT_SIZE.DEFAULT,
  lineHeight: 1.2,
  ligatures: true,
  splitLigaturesAtCursor: true,
  features: {},
});

/**
 * The CSS font family list for `family`: the chosen font, then the bundled one and the system's
 * monospaced fonts. Glyphs none of them has come from the system's fallback fonts (SI-06).
 */
export function fontStack(family) {
  const fallbacks = `"${BUNDLED_FONT}", ui-monospace, Menlo, monospace`;
  const name = String(family ?? "").trim();
  if (!name || name === BUNDLED_FONT) return fallbacks;
  return `"${name.replace(/[\\"]/g, "\\$&").replace(/[\n\r\f]/g, " ")}", ${fallbacks}`;
}

/** Whether `tag` is an OpenType feature tag: four printable ASCII characters. */
export function isFeatureTag(tag) {
  return typeof tag === "string" && /^[\x20-\x7e]{4}$/.test(tag);
}

/**
 * The CSS `font-feature-settings` for features turned on or off by tag (FNT-05), e.g.
 * `"ss01" 1, "calt" 0`, or `normal` when there are none.
 *
 * @param {Record<string, boolean>} features
 */
export function featureSettings(features) {
  const entries = Object.entries(features ?? {}).filter(([tag]) => isFeatureTag(tag) && !/["\\]/.test(tag));
  if (!entries.length) return "normal";
  return entries.map(([tag, on]) => `"${tag}" ${on ? 1 : 0}`).join(", ");
}

/**
 * Reads the Font dialog's features field: tags separated by spaces or commas, each turned off by
 * a leading `-`, e.g. `ss01 zero -calt`. Anything that isn't a tag is left out.
 *
 * @returns {Record<string, boolean>}
 */
export function parseFeatures(text) {
  const features = {};
  for (const word of String(text ?? "").split(/[\s,]+/)) {
    const off = word.startsWith("-");
    const tag = off || word.startsWith("+") ? word.slice(1) : word;
    if (isFeatureTag(tag)) features[tag] = !off;
  }
  return features;
}

/** Writes features the way `parseFeatures` reads them. */
export function formatFeatures(features) {
  return Object.entries(features ?? {})
    .map(([tag, on]) => (on ? tag : `-${tag}`))
    .join(" ");
}

/** A font size kept within what users may choose (USA-06). */
export function clampFontSize(size) {
  return Math.max(FONT_SIZE.MIN, Math.min(FONT_SIZE.MAX, Math.round(size)));
}

/**
 * A window's font size after a zoom action (TERM-15): one point bigger or smaller, or back to
 * `base`, the Font setting's size.
 */
export function zoomedFontSize(size, action, base = FONT_SIZE.DEFAULT) {
  if (action === "zoom-reset") return clampFontSize(base);
  const step = action === "zoom-in" ? 1 : action === "zoom-out" ? -1 : 0;
  return clampFontSize(size + step);
}

/**
 * The Font setting as the dialog's fields describe it. Fields still being typed, like an empty
 * size, keep the value from `current`.
 *
 * @param {{family: string, size: string, lineHeight: string, ligatures: boolean, splitLigaturesAtCursor: boolean, features: string}} fields
 * @param {typeof FONT_DEFAULTS} current
 */
export function fontFromFields(fields, current) {
  const size = Number.parseFloat(fields.size);
  const lineHeight = Number.parseFloat(fields.lineHeight);
  return {
    family: String(fields.family ?? "").trim() || current.family,
    size: Number.isFinite(size) ? clampFontSize(size) : current.size,
    lineHeight: Number.isFinite(lineHeight)
      ? Math.round(Math.max(LINE_HEIGHT.MIN, Math.min(LINE_HEIGHT.MAX, lineHeight)) * 20) / 20
      : current.lineHeight,
    ligatures: Boolean(fields.ligatures),
    splitLigaturesAtCursor: Boolean(fields.splitLigaturesAtCursor),
    features: parseFeatures(fields.features),
  };
}

/** Whether two Font settings differ in anything that changes how text is drawn. */
export function fontChanged(a, b) {
  return JSON.stringify(a ?? null) !== JSON.stringify(b ?? null);
}

/** The families the Font dialog offers: the bundled font first, then the installed ones, and
 * the chosen one even if it is no longer installed.
 *
 * @param {{name: string}[]} installed
 * @param {string} chosen
 * @returns {{value: string, label: string}[]}
 */
export function familyOptions(installed, chosen) {
  const options = [{ value: BUNDLED_FONT, label: `${BUNDLED_FONT} (built in)` }];
  for (const { name } of installed ?? []) {
    if (name !== BUNDLED_FONT) options.push({ value: name, label: name });
  }
  if (chosen && !options.some((option) => option.value === chosen)) {
    options.push({ value: chosen, label: `${chosen} (not installed)` });
  }
  return options;
}

/**
 * Whether a family needs bold drawn by Twominal (FNT-11): an installed family without a bold
 * face. The bundled font has every face, and a family that isn't installed falls back to it.
 *
 * @param {string} family
 * @param {{name: string, bold: boolean}[]} installed
 */
export function needsSyntheticBold(family, installed) {
  if (family === BUNDLED_FONT) return false;
  const found = installed?.find((candidate) => candidate.name === family);
  return Boolean(found && !found.bold);
}

// Text that most ligature fonts join, for checking that they keep the grid.
const LIGATURE_SAMPLE = "-> => != === !== <= >= && || :: ++ -- <!-- --> |> <| /* */ ### www ..= ~~>";

/**
 * Whether the current font draws its ligatures as wide as the characters they replace, so the
 * grid stays put (FNT-06). Measured in `container` with the terminal's styles; a font whose
 * ligatures change the width has them turned off.
 */
export function ligaturesKeepGrid(container) {
  const probe = document.createElement("div");
  probe.className = "terminal";
  probe.style.visibility = "hidden";
  const joined = document.createElement("span");
  const apart = document.createElement("span");
  for (const span of [joined, apart]) {
    span.style.whiteSpace = "pre";
    span.style.position = "absolute";
    span.textContent = LIGATURE_SAMPLE;
  }
  apart.style.fontVariantLigatures = "none";
  probe.append(joined, apart);
  container.append(probe);
  const same = Math.abs(joined.getBoundingClientRect().width - apart.getBoundingClientRect().width) < 0.5;
  probe.remove();
  return same;
}

/**
 * Loads the faces of `stack` the terminal uses, so cells are measured in the font itself rather
 * than a fallback. Never waits longer than `timeout` milliseconds, so a slow font can't hold up
 * the window (PERF-02).
 */
export async function loadFont(fonts, stack, size, timeout = 1000) {
  if (!fonts?.load) return;
  const faces = ["", "bold ", "italic ", "italic bold "].map((style) =>
    fonts.load(`${style}${size}px ${stack}`).catch(() => []),
  );
  let timer;
  await Promise.race([Promise.all(faces), new Promise((resolve) => (timer = setTimeout(resolve, timeout)))]);
  clearTimeout(timer);
}
