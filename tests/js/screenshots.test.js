// The screenshot tests' PNG codec and comparison, and capture.mjs's pure parts. Nothing here
// launches the app; tests/screenshots/capture.mjs does that.

import { test } from "node:test";
import assert from "node:assert/strict";
import zlib from "node:zlib";

import { chunk, compare, crc32, decode, encode, equal, tableCrc32 } from "../screenshots/png.mjs";
import {
  BACKGROUND_AT,
  CASES,
  TOLERANCE,
  backgroundCheck,
  parseArgs,
  referenceName,
  rgb,
  settingsFor,
  themeColors,
  themeSource,
} from "../screenshots/capture.mjs";

/** An RGBA image whose pixel at (x, y) is `pixel(x, y)`. */
function image(width, height, pixel) {
  const data = Buffer.alloc(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) data.set(pixel(x, y), (y * width + x) * 4);
  }
  return { width, height, data };
}

/** Pixels with something in every byte, so that every filter has work to do. */
const busy = (x, y) => [(x * 37 + y * 11) & 255, (x * 5 + y * 90 + 7) & 255, (x * y * 3 + 200) & 255, (255 - x * 9) & 255];

const paeth = (a, b, c) => {
  const p = a + b - c;
  const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
};

/**
 * A PNG made by hand, as another encoder would: `channels` 3 (RGB) or 4 (RGBA) bytes a pixel,
 * row `y` filtered with `filters[y % filters.length]`.
 */
function handMade({ width, height, data }, channels, filters, { depth = 8, interlace = 0, colorType } = {}) {
  const stride = width * channels;
  const pixels = Buffer.alloc(stride * height);
  for (let i = 0, j = 0; i < data.length; i += 4, j += channels) {
    for (let k = 0; k < channels; k++) pixels[j + k] = data[i + k];
  }
  const raw = Buffer.alloc(height * (stride + 1));
  for (let y = 0; y < height; y++) {
    const filter = filters[y % filters.length];
    raw[y * (stride + 1)] = filter;
    for (let x = 0; x < stride; x++) {
      const at = y * stride + x;
      const a = x >= channels ? pixels[at - channels] : 0;
      const b = y > 0 ? pixels[at - stride] : 0;
      const c = x >= channels && y > 0 ? pixels[at - stride - channels] : 0;
      const predicted = [0, a, b, (a + b) >> 1, paeth(a, b, c)][filter] ?? 0;
      raw[y * (stride + 1) + 1 + x] = (pixels[at] - predicted) & 255;
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = depth;
  header[9] = colorType ?? (channels === 4 ? 6 : 2);
  header[12] = interlace;
  // Image data split over two IDAT chunks, with a chunk the decoder doesn't know between.
  const compressed = zlib.deflateSync(raw);
  const half = compressed.length >> 1;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", compressed.subarray(0, half)),
    chunk("tEXt", Buffer.from("Comment\0made by hand")),
    chunk("IDAT", compressed.subarray(half)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("an encoded image decodes to the same pixels", () => {
  const original = image(13, 7, busy);
  const decoded = decode(encode(original));
  assert.equal(decoded.width, 13);
  assert.equal(decoded.height, 7);
  assert.ok(equal(decoded, original));
});

test("chunks carry the standard CRC-32", () => {
  // Every PNG ends with this IEND chunk.
  assert.deepEqual([...chunk("IEND", Buffer.alloc(0))], [0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82]);
  assert.equal(crc32(Buffer.from("123456789")), 0xcbf43926);
  assert.equal(tableCrc32(Buffer.from("123456789")), 0xcbf43926, "without zlib.crc32 too");
});

for (const [filter, name] of ["None", "Sub", "Up", "Average", "Paeth"].entries()) {
  test(`rows filtered with ${name} (${filter}) decode, in RGBA and in RGB`, () => {
    const rgba = image(9, 6, busy);
    assert.ok(equal(decode(handMade(rgba, 4, [filter])), rgba));
    const opaque = image(9, 6, (x, y) => [...busy(x, y).slice(0, 3), 255]);
    assert.ok(equal(decode(handMade(opaque, 3, [filter])), opaque), "RGB gets an opaque alpha");
  });
}

test("every filter in one image, a different one on each row", () => {
  const original = image(11, 10, busy);
  assert.ok(equal(decode(handMade(original, 4, [0, 1, 2, 3, 4, 4, 3, 2, 1, 0])), original));
});

test("PNGs it can't read are refused, saying why", () => {
  const small = image(2, 2, busy);
  assert.throws(() => decode(Buffer.from("GIF89a and more")), /not a PNG/);
  assert.throws(() => decode(handMade(small, 4, [0], { depth: 16 })), /bit depth 16.*only 8-bit RGB \(2\) or RGBA \(6\)/);
  assert.throws(() => decode(handMade(small, 4, [0], { interlace: 1 })), /interlaced/);
  assert.throws(() => decode(handMade(small, 3, [0], { colorType: 3 })), /colour type 3/);
  assert.throws(() => decode(handMade(small, 4, [5])), /unknown filter type 5/);
  const whole = encode(small);
  assert.throws(() => decode(whole.subarray(0, 40)), /cut short/);
});

test("a pixel differs only when a channel is off by more than the threshold", () => {
  const reference = image(4, 1, () => [100, 100, 100, 255]);
  const actual = image(4, 1, (x) => [[100, 100, 100, 255], [116, 84, 100, 255], [100, 100, 117, 255], [100, 100, 100, 238]][x]);
  const result = compare(reference, actual, { channel: 16, ratio: 1 });
  assert.equal(result.total, 4);
  assert.equal(result.differing, 2, "off by 16 is the same; by 17, in colour or alpha, differs");
  assert.equal(result.ratio, 0.5);
  assert.deepEqual([...result.diff.data.subarray(8, 12)], [255, 0, 0, 255], "differing pixels are red in the diff");
  assert.equal(compare(reference, actual, { channel: 17, ratio: 0 }).differing, 0);
});

test("by default at most 0.05 % of the pixels may differ", () => {
  // 2,000 pixels: one is 0.05 %, two are 0.1 %.
  const reference = image(40, 50, () => [20, 30, 40, 255]);
  const off = (count) => image(40, 50, (x, y) => (y * 40 + x < count ? [200, 30, 40, 255] : [20, 30, 40, 255]));
  assert.ok(equal(reference, image(40, 50, () => [20, 30, 40, 255])));
  assert.equal(compare(reference, off(0)).pass, true);
  assert.equal(compare(reference, off(1)).pass, true);
  assert.equal(compare(reference, off(2)).pass, false);
  assert.equal(compare(reference, off(2), { ratio: TOLERANCE / 100 }).differing, 2);
  assert.equal(compare(reference, off(2), { ratio: 0.001 }).pass, true);
});

test("pixels transparent in the reference aren't compared", () => {
  // The window's rounded corners: transparent in the reference, whatever is behind in a capture.
  const reference = image(10, 10, (x, y) => (x < 2 && y < 2 ? [0, 0, 0, 0] : [50, 60, 70, 255]));
  const actual = image(10, 10, (x, y) => (x < 2 && y < 2 ? [255, 255, 255, 255] : [50, 60, 70, 255]));
  const result = compare(reference, actual, { ratio: 0 });
  assert.equal(result.total, 96);
  assert.equal(result.differing, 0);
  assert.equal(result.pass, true);
  assert.deepEqual([...result.diff.data.subarray(0, 4)], [0, 0, 0, 0]);
});

test("images of different sizes don't match", () => {
  const result = compare(image(4, 4, busy), image(4, 5, busy));
  assert.equal(result.pass, false);
  assert.equal(result.sizeMismatch, true);
});

test("the command line: defaults, flags, options and cases", () => {
  const all = Object.keys(CASES);
  assert.deepEqual(all, ["dark-sample", "light-sample", "dark-menu", "light-menu", "plain", "dark-splash", "light-splash"]);
  assert.deepEqual(parseArgs([]), { build: true, binary: null, update: false, tolerance: 0.05, cases: all, help: false });
  assert.equal(parseArgs(["--no-build"]).build, false);
  assert.deepEqual(parseArgs(["--binary", "/tmp/old/twominal"]), {
    build: false,
    binary: "/tmp/old/twominal",
    update: false,
    tolerance: 0.05,
    cases: all,
    help: false,
  });
  assert.equal(parseArgs(["--update"]).update, true);
  assert.equal(parseArgs(["--tolerance", "0.2"]).tolerance, 0.2);
  assert.equal(parseArgs(["--tolerance", "0"]).tolerance, 0);
  assert.deepEqual(parseArgs(["plain", "dark-menu", "plain"]).cases, ["plain", "dark-menu"]);
  assert.equal(parseArgs(["-h"]).help, true);
  assert.throws(() => parseArgs(["--tolerance"]), /--tolerance needs a value/);
  assert.throws(() => parseArgs(["--binary", "--update"]), /--binary needs a value/);
  assert.throws(() => parseArgs(["--tolerance", "lots"]), /percentage from 0 to 100/);
  assert.throws(() => parseArgs(["--tolerance", "101"]), /percentage from 0 to 100/);
  assert.throws(() => parseArgs(["--fast"]), /no option --fast/);
  assert.throws(() => parseArgs(["purple-sample"]), /no case "purple-sample"/);
});

test("theme colours are read from the Rust source", () => {
  const source = `
const DARK: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0x16181D)),
    ("shadow", rgba(0x00000080)),
];
const LIGHT: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0xf6f7f9)),
];
const DARK_MORE: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0x000000)),
];`;
  assert.deepEqual(themeColors(source), {
    dark: { "term-bg": "#16181d", shadow: "#00000080" },
    light: { "term-bg": "#f6f7f9" },
  });
  assert.throws(() => themeColors("const DARK: &[(&str, Rgba)] = &[];"), /term-bg in the DARK theme/);
  assert.deepEqual(rgb("#16181d"), [0x16, 0x18, 0x1d]);
  assert.throws(() => rgb("navy"), /not a colour/);
});

test("the app's own themes have a background each, and they differ", () => {
  const { dark, light } = themeColors(themeSource());
  assert.match(dark["term-bg"], /^#[0-9a-f]{6}$/);
  assert.match(light["term-bg"], /^#[0-9a-f]{6}$/);
  assert.notEqual(dark["term-bg"], light["term-bg"]);
});

test("each case's settings: the splash only in the splash cases, no animation, and AT-18's features off in plain", () => {
  for (const [name, kase] of Object.entries(CASES)) {
    const text = settingsFor(kase);
    assert.match(text, new RegExp(`show-splash = ${name.endsWith("-splash")}`), name);
    assert.match(text, /always-show-tab-bar = true/, name);
    assert.match(text, /animations = "off"/, name);
    assert.match(text, new RegExp(`theme = "${kase.theme}"`), name);
    assert.match(text, /font-family = "Cascadia Code"\nfont-size = 13\nline-height = 1.2/, name);
    assert.match(text, /path = "\/bin\/zsh"/, name);
    assert.equal(/\[command-line\]\nenabled = false/.test(text), name === "plain", name);
    assert.equal(/\[vim\]\nenabled = false/.test(text), name === "plain", name);
  }
  assert.equal(CASES["dark-sample"].theme, "dark");
  assert.equal(CASES["light-menu"].theme, "light");
  assert.equal(CASES["dark-splash"].theme, "dark");
  assert.equal(CASES["light-splash"].theme, "light");
});

test("references are named by case and display scale", () => {
  assert.equal(referenceName("dark-sample", 2), "dark-sample@2x.png");
  assert.equal(referenceName("plain", 1), "plain@1x.png");
});

test("the background is checked near the window's bottom right, within rounding", () => {
  const scale = 2;
  const width = 300;
  const height = 280;
  const x = width - BACKGROUND_AT.right * scale;
  const y = height - BACKGROUND_AT.bottom * scale;
  const shot = image(width, height, (px, py) => (px === x && py === y ? [0x18, 0x18, 0x1d, 255] : [0, 0, 0, 255]));
  const near = backgroundCheck(shot, scale, [0x16, 0x18, 0x1d]);
  assert.deepEqual([near.x, near.y, near.off, near.pass], [x, y, 2, true]);
  assert.equal(backgroundCheck(shot, scale, [0x26, 0x18, 0x1d]).pass, false);
});
