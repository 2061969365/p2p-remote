// Deterministic Pure-JS QR Code SVG Generator (Byte Mode, ECC Level L, Versions 1..10)
// Zero external dependencies; renders crisp vector <svg> directly in frontend.

const VERSION_SPECS = [
  null,
  { size: 21, totalData: 19, ecPerBlock: 7, blocks: 1, align: [] },
  { size: 25, totalData: 34, ecPerBlock: 10, blocks: 1, align: [6, 18] },
  { size: 29, totalData: 55, ecPerBlock: 15, blocks: 1, align: [6, 22] },
  { size: 33, totalData: 80, ecPerBlock: 20, blocks: 1, align: [6, 26] },
  { size: 37, totalData: 108, ecPerBlock: 26, blocks: 1, align: [6, 30] },
  { size: 41, totalData: 136, ecPerBlock: 18, blocks: 2, align: [6, 34] },
  { size: 45, totalData: 156, ecPerBlock: 20, blocks: 2, align: [6, 22, 38] },
  { size: 49, totalData: 194, ecPerBlock: 24, blocks: 2, align: [6, 24, 42] },
  { size: 53, totalData: 232, ecPerBlock: 30, blocks: 2, align: [6, 26, 46] },
  { size: 57, totalData: 274, ecPerBlock: 18, blocks: 4, align: [6, 28, 50] },
];

// Format info for ECC Level L (01) and Mask 0..7 (15 bits, pre-masked with 0x5412)
const FORMAT_INFO_L = [
  0x77c4, 0x72f3, 0x7daa, 0x789d, 0x662f, 0x6318, 0x6c41, 0x6976,
];

// Version info (18 bits) for versions 7..10
const VERSION_INFO = {
  7: 0x07c94,
  8: 0x085bc,
  9: 0x09a99,
  10: 0x0a4d3,
};

// GF(256) log/exp tables with primitive polynomial 0x11d
const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a, b) {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGeneratorPoly(degree) {
  let poly = [1];
  for (let i = 0; i < degree; i++) {
    const next = new Array(poly.length + 1).fill(0);
    const root = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], root);
    }
    poly = next;
  }
  return poly;
}

function rsEncode(data, ecCount) {
  const gen = rsGeneratorPoly(ecCount);
  const res = new Uint8Array(data.length + ecCount);
  res.set(data, 0);
  for (let i = 0; i < data.length; i++) {
    const factor = res[i];
    if (factor !== 0) {
      for (let j = 0; j < gen.length; j++) {
        res[i + j] ^= gfMul(gen[j], factor);
      }
    }
  }
  return res.slice(data.length);
}

function utf8Bytes(str) {
  if (typeof TextEncoder !== "undefined") {
    return new TextEncoder().encode(str);
  }
  return Uint8Array.from(Buffer.from(str, "utf8"));
}

function selectVersion(byteLen) {
  for (let v = 1; v < VERSION_SPECS.length; v++) {
    const spec = VERSION_SPECS[v];
    const headerBits = 4 + (v <= 9 ? 8 : 16);
    const capacityBytes = Math.floor((spec.totalData * 8 - headerBits) / 8);
    if (byteLen <= capacityBytes) return v;
  }
  throw new Error(`QR payload too long (${byteLen} bytes, max 271 bytes)`);
}

function buildDataCodewords(bytes, version) {
  const spec = VERSION_SPECS[version];
  const bits = [];
  const pushBits = (val, len) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1);
  };

  // Mode indicator: Byte (0100)
  pushBits(0b0100, 4);
  // Character count indicator
  pushBits(bytes.length, version <= 9 ? 8 : 16);
  // Data bytes
  for (const b of bytes) pushBits(b, 8);

  const maxBits = spec.totalData * 8;
  const termLen = Math.min(4, maxBits - bits.length);
  pushBits(0, termLen);
  while (bits.length % 8 !== 0) bits.push(0);

  const codewords = [];
  for (let i = 0; i < bits.length; i += 8) {
    let byte = 0;
    for (let j = 0; j < 8; j++) byte = (byte << 1) | bits[i + j];
    codewords.push(byte);
  }

  let padIdx = 0;
  const padBytes = [0xec, 0x11];
  while (codewords.length < spec.totalData) {
    codewords.push(padBytes[padIdx % 2]);
    padIdx++;
  }

  return Uint8Array.from(codewords);
}

function interleaveBlocks(dataBytes, version) {
  const spec = VERSION_SPECS[version];
  const numBlocks = spec.blocks;
  const shortLen = Math.floor(dataBytes.length / numBlocks);
  const longBlocks = dataBytes.length % numBlocks;

  const dataBlocks = [];
  const ecBlocks = [];
  let offset = 0;
  for (let b = 0; b < numBlocks; b++) {
    const len = shortLen + (b >= numBlocks - longBlocks ? 1 : 0);
    const block = dataBytes.slice(offset, offset + len);
    offset += len;
    dataBlocks.push(block);
    ecBlocks.push(rsEncode(block, spec.ecPerBlock));
  }

  const out = [];
  const maxDataLen = shortLen + (longBlocks > 0 ? 1 : 0);
  for (let i = 0; i < maxDataLen; i++) {
    for (const block of dataBlocks) {
      if (i < block.length) out.push(block[i]);
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const ec of ecBlocks) {
      out.push(ec[i]);
    }
  }
  return out;
}

function createMatrix(size) {
  return Array.from({ length: size }, () => new Uint8Array(size));
}

function setFinder(modules, reserved, row, col) {
  const size = modules.length;
  for (let r = -1; r <= 7; r++) {
    for (let c = -1; c <= 7; c++) {
      const rr = row + r;
      const cc = col + c;
      if (rr < 0 || cc < 0 || rr >= size || cc >= size) continue;
      reserved[rr][cc] = 1;
      const inOuter = r === 0 || r === 6 || c === 0 || c === 6;
      const inInner = r >= 2 && r <= 4 && c >= 2 && c <= 4;
      const inBox = r >= 0 && r <= 6 && c >= 0 && c <= 6;
      modules[rr][cc] = inBox && (inOuter || inInner) ? 1 : 0;
    }
  }
}

function setAlignment(modules, reserved, row, col) {
  for (let r = -2; r <= 2; r++) {
    for (let c = -2; c <= 2; c++) {
      const rr = row + r;
      const cc = col + c;
      reserved[rr][cc] = 1;
      const dark = Math.max(Math.abs(r), Math.abs(c)) === 2 || (r === 0 && c === 0);
      modules[rr][cc] = dark ? 1 : 0;
    }
  }
}

function applyFormatInfo(modules, reserved, mask) {
  const size = modules.length;
  const bits = FORMAT_INFO_L[mask];

  for (let i = 0; i < 15; i++) {
    const bit = (bits >>> i) & 1;
    // Vertical
    if (i < 6) {
      modules[i][8] = bit;
      reserved[i][8] = 1;
    } else if (i < 8) {
      modules[i + 1][8] = bit;
      reserved[i + 1][8] = 1;
    } else {
      modules[size - 15 + i][8] = bit;
      reserved[size - 15 + i][8] = 1;
    }
    // Horizontal
    if (i < 8) {
      modules[8][size - i - 1] = bit;
      reserved[8][size - i - 1] = 1;
    } else if (i < 9) {
      modules[8][15 - i] = bit;
      reserved[8][15 - i] = 1;
    } else {
      modules[8][15 - i - 1] = bit;
      reserved[8][15 - i - 1] = 1;
    }
  }
  modules[size - 8][8] = 1;
  reserved[size - 8][8] = 1;
}

function applyVersionInfo(modules, reserved, version) {
  const info = VERSION_INFO[version];
  if (!info) return;
  const size = modules.length;
  for (let i = 0; i < 18; i++) {
    const bit = (info >>> i) & 1;
    const r = Math.floor(i / 3);
    const c = (i % 3) + size - 11;
    modules[r][c] = bit;
    reserved[r][c] = 1;
    modules[c][r] = bit;
    reserved[c][r] = 1;
  }
}

/**
 * Encodes text into a 2D QR boolean/0-1 matrix.
 * Exported for testing and custom canvas/SVG rendering.
 */
export function encodeQrMatrix(text) {
  const bytes = utf8Bytes(String(text || ""));
  const version = selectVersion(bytes.length);
  const spec = VERSION_SPECS[version];
  const size = spec.size;

  const data = buildDataCodewords(bytes, version);
  const codewords = interleaveBlocks(data, version);

  const modules = createMatrix(size);
  const reserved = createMatrix(size);

  // Finder patterns
  setFinder(modules, reserved, 0, 0);
  setFinder(modules, reserved, 0, size - 7);
  setFinder(modules, reserved, size - 7, 0);

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    const bit = i % 2 === 0 ? 1 : 0;
    modules[6][i] = bit;
    reserved[6][i] = 1;
    modules[i][6] = bit;
    reserved[i][6] = 1;
  }

  // Alignment patterns
  const centers = spec.align;
  for (const r of centers) {
    for (const c of centers) {
      if (reserved[r][c]) continue;
      setAlignment(modules, reserved, r, c);
    }
  }

  const mask = 0; // (r + c) % 2 === 0
  applyFormatInfo(modules, reserved, mask);
  applyVersionInfo(modules, reserved, version);

  // Place data bits in zig-zag order
  let bitIndex = 0;
  const totalBits = codewords.length * 8;
  let upward = true;
  for (let col = size - 1; col > 0; col -= 2) {
    if (col === 6) col--;
    for (let i = 0; i < size; i++) {
      const r = upward ? size - 1 - i : i;
      for (let dc = 0; dc < 2; dc++) {
        const c = col - dc;
        if (reserved[r][c]) continue;
        let bit = 0;
        if (bitIndex < totalBits) {
          bit = (codewords[bitIndex >>> 3] >>> (7 - (bitIndex & 7))) & 1;
          bitIndex++;
        }
        // Apply mask 0
        if ((r + c) % 2 === 0) bit ^= 1;
        modules[r][c] = bit;
      }
    }
    upward = !upward;
  }

  return { version, size, modules };
}

/**
 * Renders a deterministic QR Code SVG string for the given payload text.
 */
export function renderQrSvg(
  text,
  { size = 180, quietZone = 3, darkColor = "#0f1d28", lightColor = "#ffffff" } = {},
) {
  const { size: count, modules } = encodeQrMatrix(text);
  const viewSize = count + quietZone * 2;
  const rects = [];

  for (let r = 0; r < count; r++) {
    for (let c = 0; c < count; c++) {
      if (modules[r][c]) {
        rects.push(`<rect x="${c + quietZone}" y="${r + quietZone}" width="1" height="1"/>`);
      }
    }
  }

  return [
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${viewSize} ${viewSize}" width="${size}" height="${size}" role="img" aria-label="Android 绑定二维码" shape-rendering="crispEdges">`,
    `<rect width="${viewSize}" height="${viewSize}" fill="${lightColor}"/>`,
    `<g fill="${darkColor}">${rects.join("")}</g>`,
    `</svg>`,
  ].join("");
}
