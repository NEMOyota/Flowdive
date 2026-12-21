// Regenerate the 32x32 app resource with Node. 32-bit bottom-up DIB + AND mask.
import { writeFileSync } from "node:fs";
const bytes = Buffer.alloc(22 + 40 + 32 * 32 * 4 + 128);
bytes[2] = 1;
bytes[4] = 1;
bytes[6] = bytes[7] = 32;
bytes[10] = 1;
bytes[12] = 32;
bytes.writeUInt32LE(bytes.length - 22, 14);
bytes[18] = 22;
bytes[22] = 40;
bytes[26] = 32;
bytes[30] = 64;
bytes[34] = 1;
bytes[36] = 32;
for (let y = 0; y < 32; y++)
  for (let x = 0; x < 32; x++) {
    const offset = 62 + ((31 - y) * 32 + x) * 4;
    const dist = Math.hypot(
      Math.max(0, Math.abs(x - 15.5) - 7),
      Math.max(0, Math.abs(y - 15.5) - 7),
    );
    const stripe = [5, 9, 14, 8].some(
      (h, i) => Math.abs(x - 8 - i * 5) < 2 && Math.abs(y - 16) < h * 0.7,
    );
    bytes.writeUInt32LE(
      dist > 8 ? 0 : stripe ? 0xff6befcc : 0xff132733,
      offset,
    );
  }
writeFileSync(
  new URL("../apps/desktop/src-tauri/icons/icon.ico", import.meta.url),
  bytes,
);
