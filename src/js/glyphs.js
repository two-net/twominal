// Box drawing, block elements and Powerline separators, drawn by Twominal rather than taken from
// the font (FNT-10). A font draws them for its own line height, so at any other they leave gaps;
// drawn here, every line reaches the cell's edge and joins its neighbour at any size and line
// height, whatever the font covers.
//
// Shapes are plain geometry in CSS pixels for one cell `{width, height}`; the terminal view turns
// them into SVG.

/** Whether Twominal draws `ch` itself: U+2500–U+259F and the Powerline separators U+E0B0–U+E0B3. */
export function isGlyph(ch) {
  const code = ch?.length === 1 ? ch.charCodeAt(0) : -1;
  return (code >= 0x2500 && code <= 0x259f) || (code >= 0xe0b0 && code <= 0xe0b3);
}

// Lines U+2500–U+257F as their four arms, up, right, down and left: 0 none, 1 light, 2 heavy.
// "." marks characters drawn another way (dashes, double lines, arcs and diagonals).
// prettier-ignore
const ARMS = [
  "0101", "0202", "1010", "2020", ".", ".", ".", ".", ".", ".", ".", ".", // 2500–250B
  "0110", "0210", "0120", "0220", "0011", "0012", "0021", "0022",         // 250C–2513
  "1100", "1200", "2100", "2200", "1001", "1002", "2001", "2002",         // 2514–251B
  "1110", "1210", "2110", "1120", "2120", "2210", "1220", "2220",         // 251C–2523
  "1011", "1012", "2011", "1021", "2021", "2012", "1022", "2022",         // 2524–252B
  "0111", "0112", "0211", "0212", "0121", "0122", "0221", "0222",         // 252C–2533
  "1101", "1102", "1201", "1202", "2101", "2102", "2201", "2202",         // 2534–253B
  "1111", "1112", "1211", "1212", "2111", "1121", "2121", "2112",         // 253C–2543
  "2211", "1122", "1221", "2212", "1222", "2122", "2221", "2222",         // 2544–254B
];
// prettier-ignore
const HALF_ARMS = [
  "0001", "1000", "0100", "0010", "0002", "2000", "0200", "0020",         // 2574–257B
  "0201", "1020", "0102", "2010",                                         // 257C–257F
];

// Dashed lines: [horizontal, heavy, dashes] for U+2504–U+250B and U+254C–U+254F.
const DASHES = {
  0x2504: [true, false, 3], 0x2505: [true, true, 3], 0x2506: [false, false, 3], 0x2507: [false, true, 3],
  0x2508: [true, false, 4], 0x2509: [true, true, 4], 0x250a: [false, false, 4], 0x250b: [false, true, 4],
  0x254c: [true, false, 2], 0x254d: [true, true, 2], 0x254e: [false, false, 2], 0x254f: [false, true, 2],
};

// Double lines U+2550–U+256C as light strokes between named positions. On each axis, "a" is the
// near edge, "b" the outer line of a double pair, "c" the centre, "d" the inner line and "e" the
// far edge. "H y x1 x2" is a horizontal stroke, "V x y1 y2" a vertical one.
// prettier-ignore
const DOUBLE = [
  "H b a e|H d a e",                                  // ═
  "V b a e|V d a e",                                  // ║
  "H b c e|H d c e|V c b e",                          // ╒
  "H c b e|V b c e|V d c e",                          // ╓
  "H b b e|V b b e|H d d e|V d d e",                  // ╔
  "H b a c|H d a c|V c b e",                          // ╕
  "H c a d|V b c e|V d c e",                          // ╖
  "H b a d|V d b e|H d a b|V b d e",                  // ╗
  "H b c e|H d c e|V c a d",                          // ╘
  "H c b e|V b a c|V d a c",                          // ╙
  "V b a d|H d b e|V d a b|H b d e",                  // ╚
  "H b a c|H d a c|V c a d",                          // ╛
  "H c a d|V b a c|V d a c",                          // ╜
  "V d a d|H d a d|V b a b|H b a b",                  // ╝
  "V c a e|H b c e|H d c e",                          // ╞
  "V b a e|V d a e|H c d e",                          // ╟
  "V b a e|V d a b|V d d e|H b d e|H d d e",          // ╠
  "V c a e|H b a c|H d a c",                          // ╡
  "V b a e|V d a e|H c a b",                          // ╢
  "V d a e|V b a b|V b d e|H b a b|H d a b",          // ╣
  "H b a e|H d a e|V c d e",                          // ╤
  "H c a e|V b c e|V d c e",                          // ╥
  "H b a e|H d a b|H d d e|V b d e|V d d e",          // ╦
  "H b a e|H d a e|V c a b",                          // ╧
  "H c a e|V b a c|V d a c",                          // ╨
  "H d a e|H b a b|H b d e|V b a b|V d a b",          // ╩
  "V c a e|H b a e|H d a e",                          // ╪
  "V b a e|V d a e|H c a e",                          // ╫
  "H b a b|H b d e|H d a b|H d d e|V b a b|V b d e|V d a b|V d d e", // ╬
];

/**
 * The thickness of light and heavy lines in a cell, in CSS pixels.
 *
 * @param {{width: number, height: number}} cell
 */
export function lineWidths(cell) {
  const light = Math.max(1, Math.round(cell.width / 8));
  return { light, heavy: 2 * light };
}

/**
 * The shapes that draw `ch` in one cell at the origin, or an empty list for other characters.
 * A rect is `{x, y, w, h}` with an optional `opacity`. A path is `{path}`, a list of SVG
 * commands such as `["M", x, y]`, filled, or drawn as a line `stroke` pixels wide when it has one.
 *
 * @param {string} ch
 * @param {{width: number, height: number}} cell
 * @returns {({x: number, y: number, w: number, h: number, opacity?: number} | {path: (string|number)[][], stroke?: number})[]}
 */
export function glyphShapes(ch, cell) {
  if (!isGlyph(ch)) return [];
  const code = ch.charCodeAt(0);
  const { width: w, height: h } = cell;
  const { light } = lineWidths(cell);

  if (code <= 0x254b && ARMS[code - 0x2500] !== ".") return arms(ARMS[code - 0x2500], cell);
  if (code >= 0x2574 && code <= 0x257f) return arms(HALF_ARMS[code - 0x2574], cell);
  if (code in DASHES) return dashes(...DASHES[code], cell);
  if (code >= 0x2550 && code <= 0x256c) return doubles(DOUBLE[code - 0x2550], cell);

  // Arcs end at the middle of two edges, where the light lines of their neighbours meet them.
  if (code >= 0x256d && code <= 0x2570) {
    const cx = w / 2;
    const cy = Math.round((h - light) / 2) + light / 2;
    const r = Math.min(cx, cy, h - cy);
    const [edgeX, toX, sweep, edgeY, toY] = {
      0x256d: [w, cx + r, 0, h, cy + r],
      0x256e: [0, cx - r, 1, h, cy + r],
      0x256f: [0, cx - r, 0, 0, cy - r],
      0x2570: [w, cx + r, 1, 0, cy - r],
    }[code];
    const path = [["M", edgeX, cy], ["L", toX, cy], ["A", r, r, 0, 0, sweep, cx, toY], ["L", cx, edgeY]];
    return [{ path, stroke: light }];
  }
  if (code >= 0x2571 && code <= 0x2573) {
    const rising = { path: [["M", w, 0], ["L", 0, h]], stroke: light };
    const falling = { path: [["M", 0, 0], ["L", w, h]], stroke: light };
    return code === 0x2571 ? [rising] : code === 0x2572 ? [falling] : [rising, falling];
  }

  if (code >= 0x2580 && code <= 0x259f) return blocks(code, cell);

  // Powerline separators fill the cell's full height, so they meet the backgrounds beside them.
  const mid = h / 2;
  const inset = light / 2;
  switch (code) {
    case 0xe0b0:
      return [{ path: [["M", 0, 0], ["L", w, mid], ["L", 0, h], ["Z"]] }];
    case 0xe0b2:
      return [{ path: [["M", w, 0], ["L", 0, mid], ["L", w, h], ["Z"]] }];
    case 0xe0b1:
      return [{ path: [["M", 0, 0], ["L", w - inset, mid], ["L", 0, h]], stroke: light }];
    default:
      return [{ path: [["M", w, 0], ["L", inset, mid], ["L", w, h]], stroke: light }];
  }
}

/** Straight light and heavy lines from the centre to each edge with an arm. */
function arms(spec, cell) {
  const { width: w, height: h } = cell;
  const { light, heavy } = lineWidths(cell);
  const [up, right, down, left] = [...spec].map((weight) => [0, light, heavy][Number(weight)]);
  // Lines sit on the centre; horizontal ones on whole pixels, as rows start on whole pixels.
  const top = (t) => Math.round((h - t) / 2);
  const cx = w / 2;
  // Each arm runs past the centre to the far side of the widest line across it, so joints fill.
  const across = { v: Math.max(left, right), h: Math.max(up, down) };
  const shapes = [];
  if (up) shapes.push({ x: cx - up / 2, y: 0, w: up, h: centreEnd(top, across.v, h) });
  if (down) {
    const y = across.v ? top(across.v) : h / 2;
    shapes.push({ x: cx - down / 2, y, w: down, h: h - y });
  }
  if (left) shapes.push({ x: 0, y: top(left), w: across.h ? cx + across.h / 2 : cx, h: left });
  if (right) {
    const x = across.h ? cx - across.h / 2 : cx;
    shapes.push({ x, y: top(right), w: w - x, h: right });
  }
  return shapes.map(round);
}

/** Where an arm from the top edge stops: the bottom of the widest line across it, or the centre. */
function centreEnd(top, across, h) {
  return across ? top(across) + across : h / 2;
}

function dashes(horizontal, heavyLine, count, cell) {
  const { width: w, height: h } = cell;
  const { light, heavy } = lineWidths(cell);
  const t = heavyLine ? heavy : light;
  const length = horizontal ? w : h;
  const step = length / count;
  // Each dash is centred in its share of the cell, so the gaps repeat evenly across cells.
  const dash = step * 0.6;
  return Array.from({ length: count }, (_, i) => {
    const start = i * step + (step - dash) / 2;
    return horizontal
      ? round({ x: start, y: Math.round((h - t) / 2), w: dash, h: t })
      : round({ x: (w - t) / 2, y: start, w: t, h: dash });
  });
}

function doubles(spec, cell) {
  const { width: w, height: h } = cell;
  const { light } = lineWidths(cell);
  const cy = Math.round((h - light) / 2) + light / 2;
  const at = {
    x: { a: 0, b: w / 2 - light, c: w / 2, d: w / 2 + light, e: w },
    y: { a: 0, b: cy - light, c: cy, d: cy + light, e: h },
  };
  const half = light / 2;
  // Strokes reach half a line past an inner end, to fill the corner they make with another.
  const from = (axis, key) => at[axis][key] - (key === "a" ? 0 : half);
  const to = (axis, key) => at[axis][key] + (key === "e" ? 0 : half);
  return spec.split("|").map((stroke) => {
    const [dir, pos, start, end] = stroke.split(" ");
    if (dir === "H") {
      const x = from("x", start);
      return round({ x, y: at.y[pos] - half, w: to("x", end) - x, h: light });
    }
    const y = from("y", start);
    return round({ x: at.x[pos] - half, y, w: light, h: to("y", end) - y });
  });
}

function blocks(code, cell) {
  const { width: w, height: h } = cell;
  // Vertical eighths fall on whole pixels, as rows start on whole pixels.
  const row = (eighths) => Math.round((h * eighths) / 8);
  const rect = (x, y, width, height, opacity) => round({ x, y, w: width, h: height, ...(opacity && { opacity }) });
  const lower = (eighths) => rect(0, row(8 - eighths), w, h - row(8 - eighths));
  const leftPart = (eighths) => rect(0, 0, (w * eighths) / 8, h);
  const quadrant = { ul: rect(0, 0, w / 2, row(4)), ur: rect(w / 2, 0, w / 2, row(4)) };
  quadrant.ll = rect(0, row(4), w / 2, h - row(4));
  quadrant.lr = rect(w / 2, row(4), w / 2, h - row(4));
  const quads = (...keys) => keys.map((key) => quadrant[key]);
  if (code === 0x2580) return [rect(0, 0, w, row(4))];
  if (code <= 0x2588) return [lower(code - 0x2580)];
  if (code <= 0x258f) return [leftPart(0x2590 - code)];
  switch (code) {
    case 0x2590:
      return [rect(w / 2, 0, w / 2, h)];
    case 0x2591:
      return [rect(0, 0, w, h, 0.25)];
    case 0x2592:
      return [rect(0, 0, w, h, 0.5)];
    case 0x2593:
      return [rect(0, 0, w, h, 0.75)];
    case 0x2594:
      return [rect(0, 0, w, row(1))];
    case 0x2595:
      return [rect((w * 7) / 8, 0, w / 8, h)];
    case 0x2596:
      return quads("ll");
    case 0x2597:
      return quads("lr");
    case 0x2598:
      return quads("ul");
    case 0x2599:
      return quads("ul", "ll", "lr");
    case 0x259a:
      return quads("ul", "lr");
    case 0x259b:
      return quads("ul", "ur", "ll");
    case 0x259c:
      return quads("ul", "ur", "lr");
    case 0x259d:
      return quads("ur");
    case 0x259e:
      return quads("ur", "ll");
    default:
      return quads("ur", "ll", "lr");
  }
}

/** A number rounded to hundredths, for short path data. */
function n(value) {
  return Math.round(value * 100) / 100;
}

function round(rect) {
  return { ...rect, x: n(rect.x), y: n(rect.y), w: n(rect.w), h: n(rect.h) };
}

/**
 * The SVG paths that draw `text`, characters Twominal draws itself, one per cell from the left:
 * solid fills, then each shade and each stroke width. A stroke path is `{d, stroke}`; a fill
 * path is `{d}` with an optional `opacity`.
 *
 * @param {string} text
 * @param {{width: number, height: number}} cell
 * @returns {{d: string, opacity?: number, stroke?: number}[]}
 */
export function glyphPaths(text, cell) {
  const key = `${cell.width}x${cell.height}:${text}`;
  const cached = pathCache.get(key);
  if (cached) return cached;
  const groups = new Map();
  const add = (group, d) => groups.set(group, (groups.get(group) ?? "") + d);
  [...text].forEach((ch, index) => {
    const dx = index * cell.width;
    for (const shape of glyphShapes(ch, cell)) {
      if ("path" in shape) {
        add(shape.stroke ? `stroke:${shape.stroke}` : "fill:1", pathData(shape.path, dx));
      } else {
        add(`fill:${shape.opacity ?? 1}`, `M${n(shape.x + dx)} ${shape.y}h${shape.w}v${shape.h}h${-shape.w}z`);
      }
    }
  });
  const paths = [...groups].map(([group, d]) => {
    const [kind, value] = group.split(":");
    if (kind === "stroke") return { d, stroke: Number(value) };
    return Number(value) === 1 ? { d } : { d, opacity: Number(value) };
  });
  pathCache.set(key, paths);
  if (pathCache.size > PATH_CACHE_SIZE) pathCache.delete(pathCache.keys().next().value);
  return paths;
}

const PATH_CACHE_SIZE = 512;
const pathCache = new Map();

/** SVG path data for a list of commands, moved right by `dx`. */
function pathData(path, dx) {
  return path
    .map(([command, ...args]) => {
      // The x of a point: M and L take x first, A its sixth argument.
      const values = args.map((value, i) =>
        (command === "A" ? i === 5 : i === 0) ? n(value + dx) : n(value),
      );
      return command + values.join(" ");
    })
    .join("");
}
