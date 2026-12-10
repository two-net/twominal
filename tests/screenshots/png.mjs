// Just enough PNG for the screenshot tests, with nothing but node:zlib: decoding 8-bit RGB and
// RGBA images that aren't interlaced, as screencapture and sips write them; encoding RGBA; and
// comparing two images pixel by pixel. An image is `{width, height, data}`, with `data` four
// bytes a pixel, RGBA, row by row from the top.

import zlib from "node:zlib";

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

let table = null;
/** CRC-32 as PNG chunks use it, from a table, for a Node without zlib.crc32 (before 22.2). */
export function tableCrc32(bytes) {
  table ??= Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  let crc = 0xffffffff;
  for (const byte of bytes) crc = table[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

/** CRC-32 as PNG chunks use it; zlib's own where this Node has it. */
export const crc32 = (bytes) => (zlib.crc32 ? zlib.crc32(bytes) : tableCrc32(bytes));

/** One chunk: its length, type, data and CRC. */
export function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, "latin1");
  Buffer.from(data).copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

const paeth = (a, b, c) => {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
};

/** The image in a PNG file's bytes. Throws, saying why, for any PNG it can't read. */
export function decode(bytes) {
  const buffer = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (buffer.length < 8 || !SIGNATURE.equals(buffer.subarray(0, 8))) throw new Error("not a PNG file");
  let header = null;
  let ended = false;
  const compressed = [];
  for (let at = 8; !ended && at + 12 <= buffer.length; ) {
    const length = buffer.readUInt32BE(at);
    const type = buffer.toString("latin1", at + 4, at + 8);
    const data = buffer.subarray(at + 8, at + 8 + length);
    if (data.length < length) throw new Error(`PNG cut short in its ${type} chunk`);
    at += 12 + length;
    if (type === "IHDR") {
      header = {
        width: data.readUInt32BE(0),
        height: data.readUInt32BE(4),
        depth: data[8],
        colorType: data[9],
        interlace: data[12],
      };
    } else if (type === "IDAT") compressed.push(data);
    else if (type === "IEND") ended = true;
  }
  if (!header) throw new Error("PNG without a header (IHDR)");
  if (!ended) throw new Error("PNG cut short: it has no end (IEND)");
  const { width, height, depth, colorType, interlace } = header;
  const channels = { 2: 3, 6: 4 }[colorType];
  if (depth !== 8 || !channels || interlace !== 0) {
    throw new Error(
      `can't read this PNG: bit depth ${depth}, colour type ${colorType}, ${interlace ? "interlaced" : "not interlaced"}; ` +
        "only 8-bit RGB (2) or RGBA (6), not interlaced",
    );
  }
  const raw = zlib.inflateSync(Buffer.concat(compressed));
  const stride = width * channels;
  if (raw.length < height * (stride + 1)) throw new Error("PNG image data cut short");
  const pixels = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    if (filter > 4) throw new Error(`PNG row ${y} has unknown filter type ${filter}`);
    const line = y * (stride + 1) + 1;
    const out = y * stride;
    for (let x = 0; x < stride; x++) {
      // The bytes to the left, above, and above to the left: the filters' a, b and c.
      const a = x >= channels ? pixels[out + x - channels] : 0;
      const b = y > 0 ? pixels[out - stride + x] : 0;
      let predicted = 0;
      if (filter === 1) predicted = a;
      else if (filter === 2) predicted = b;
      else if (filter === 3) predicted = (a + b) >> 1;
      else if (filter === 4) predicted = paeth(a, b, x >= channels && y > 0 ? pixels[out - stride + x - channels] : 0);
      pixels[out + x] = (raw[line + x] + predicted) & 0xff;
    }
  }
  if (channels === 4) return { width, height, data: pixels };
  const data = Buffer.alloc(width * height * 4);
  for (let i = 0, j = 0; i < pixels.length; i += 3, j += 4) {
    data[j] = pixels[i];
    data[j + 1] = pixels[i + 1];
    data[j + 2] = pixels[i + 2];
    data[j + 3] = 0xff;
  }
  return { width, height, data };
}

/** A PNG file's bytes for an RGBA image, each row unfiltered. */
export function encode({ width, height, data }) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 6;
  const stride = width * 4;
  const raw = Buffer.alloc(height * (stride + 1));
  for (let y = 0; y < height; y++) {
    Buffer.from(data.buffer, data.byteOffset + y * stride, stride).copy(raw, y * (stride + 1) + 1);
  }
  return Buffer.concat([
    SIGNATURE,
    chunk("IHDR", header),
    chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Whether two images are the same, pixel for pixel. */
export function equal(a, b) {
  return a.width === b.width && a.height === b.height && Buffer.from(a.data).equals(Buffer.from(b.data));
}

/**
 * Compares `actual` with `reference`. A pixel differs when any channel, alpha included, is off by
 * more than `channel`; pixels transparent in the reference, such as the window's rounded corners,
 * aren't compared. It passes when at most `ratio` of the pixels compared differ. `diff` shows
 * the reference faded, with the pixels that differ in red.
 */
export function compare(reference, actual, { channel = 16, ratio = 0.0005 } = {}) {
  if (reference.width !== actual.width || reference.height !== actual.height) {
    return {
      pass: false,
      sizeMismatch: true,
      differing: null,
      total: reference.width * reference.height,
      ratio: 1,
      diff: null,
    };
  }
  const { width, height } = reference;
  const a = reference.data;
  const b = actual.data;
  const diff = Buffer.alloc(width * height * 4);
  let total = 0;
  let differing = 0;
  for (let i = 0; i < a.length; i += 4) {
    if (a[i + 3] === 0) continue;
    total++;
    let off = false;
    for (let k = 0; k < 4; k++) if (Math.abs(a[i + k] - b[i + k]) > channel) off = true;
    if (off) {
      differing++;
      diff.set([255, 0, 0, 255], i);
    } else {
      const grey = (a[i] * 0.299 + a[i + 1] * 0.587 + a[i + 2] * 0.114) | 0;
      const faded = 255 - ((255 - grey) >> 2);
      diff.set([faded, faded, faded, 255], i);
    }
  }
  const share = total ? differing / total : 0;
  return { pass: share <= ratio, sizeMismatch: false, differing, total, ratio: share, diff: { width, height, data: diff } };
}
