// No match contents in errors or CI logs. Never scan the runner's environment.
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, lstatSync } from "node:fs";
import { join } from "node:path";
import assert from "node:assert/strict";
const flags = [
  /-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----/,
  /(?:gh[pousr]_|github_pat_|sk-)[A-Za-z0-9_-]{22,}/,
  /(?:password|api[_-]?key|secret|access[_-]?token)\s*[:=]\s*["'][^"'\n]{6,}["']/i,
  // A NUL terminates a literal in the PE string table. Do not join a URL
  // with an unrelated pointer containing 0x40 in the next data object.
  /(?:ssh|https?):\/\/[^\/\s:@\0]+:[^\/\s@\0]+@/i,
  /\b[A-Za-z0-9_.-]+@[\w.-]+:\d{2,5}\b/,
];
function scan(input) {
  // OpenSSH security-key algorithm tag, not an API token.
  const text = input.replaceAll(
    "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com",
    "",
  );
  // No sensitive literal is passed to the exception.
  if (flags.some((p) => p.test(text)))
    throw Error("Potential credential. Review locally.");
}
function safe(bytes) {
  scan(bytes.toString("latin1"));
  // Windows also embeds UTF-16 strings, including at odd offsets.
  for (const offset of [0, 1]) scan(bytes.toString("utf16le", offset));
}
function source() {
  const names = execFileSync("git", [
    "ls-files",
    "--cached",
    "--others",
    "--exclude-standard",
    "-z",
  ])
    .toString()
    .split("\0")
    .filter(Boolean);
  assert(
    names.includes("Cargo.lock") &&
      names.includes("apps/desktop/package-lock.json"),
  );
  for (const name of names) {
    if (
      !lstatSync(name).isFile() ||
      /(^|\/)(\.env[^/]*|id_rsa|id_ed25519|nemo_known_hosts)$|\.(exe|zip|db|pem|pfx|key|p12|ppk|gguf|onnx|safetensors|wav|mp3|mp4|webm|jpg|png|bmp|jpeg|log|pyc|dll)$/i.test(
        name,
      )
    )
      throw Error("Unexpected tracked payload");
    safe(readFileSync(name));
  }
  console.log("Checked source files:", names.length);
}
function portable(dir) {
  const names = readdirSync(dir).sort();
  const allowed = process.argv.includes("--gnu")
    ? ["Flowdive.exe", "WebView2Loader.dll"]
    : ["Flowdive.exe"];
  if (names.join() !== allowed.join())
    throw Error("Unexpected portable file list");
  for (const file of names) {
    const path = join(dir, file);
    if (!lstatSync(path).isFile())
      throw Error("Portable entries must be regular files");
    const b = readFileSync(path);
    if (
      b.length < 65536 ||
      b.length > 90 * 1024 ** 2 ||
      b.readUInt16LE(0) !== 0x5a4d
    )
      throw Error("Unexpected binary size or format");
    const pe = b.readUInt32LE(0x3c);
    if (b.readUInt32LE(pe) !== 0x4550 || b.readUInt16LE(pe + 4) !== 0x8664)
      throw Error("Expected Windows x64 PE");
    if (
      /(?:onnxruntime|python3\d+|pyside6|qt6core)\.dll/i.test(
        b.toString("latin1"),
      )
    )
      throw Error("Forbidden library");
    safe(b);
  }
  console.log("Portable payload validated");
}
if (process.argv[2] === "source") source();
else if (process.argv[2] === "portable") portable(process.argv[3]);
else if (process.argv[2] === "self-test") {
  for (const s of [
    "ghp_" + "a".repeat(32),
    "password=" + '"example-secret"',
    "-----BEGIN " + "OPENSSH PRIVATE KEY-----",
    ...["http", "https", "ssh"].map(
      (scheme) =>
        scheme + "://" + "someone" + ":" + "p%40ss" + "@" + "example.invalid",
    ),
  ]) {
    for (const encoding of ["utf8", "utf16le"]) {
      const sample = Buffer.from(s, encoding);
      assert.throws(() => safe(sample));
      assert.throws(() =>
        safe(Buffer.concat([Buffer.from([0]), sample, Buffer.from([0])])),
      );
    }
  }
  for (const encoding of ["utf8", "utf16le"]) {
    safe(Buffer.from("http://localhost:5173\0\0\0\u0001" + "@", encoding));
  }
  safe(Buffer.from("token provided at runtime"));
} else throw Error("Expected source, portable or self-test");
