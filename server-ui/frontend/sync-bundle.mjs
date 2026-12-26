import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";

const generated = new URL("../web/generated/", import.meta.url);
const dist = new URL("./dist/", import.meta.url);
const name = "server-signin";
const check = process.argv.includes("--check");
// Rust serves one Vite entry. Any additional output needs an explicit delivery path.
const expected = new Set([name + ".js", name + ".licenses.json"]);
for (const entry of await readdir(dist, { withFileTypes: true })) {
  if (!entry.isFile() || !expected.delete(entry.name)) {
    throw new Error(`Unexpected Vite output: ${entry.name}. Only the entry and its license inventory may ship.`);
  }
}
if (expected.size) throw new Error(`Missing Vite output: ${[...expected].join(", ")}.`);
const bundle = await readFile(new URL(name + ".js", dist));
// Check the bytes served by Rust, including the React runtime.
const maxBundleBytes = 256 * 1024;
if (bundle.length > maxBundleBytes) {
  throw new Error(`${name}.js is ${bundle.length} bytes (budget ${maxBundleBytes}). Inspect build mode and dependencies before embedding it.`);
}
const licenses = JSON.parse(await readFile(new URL(name + ".licenses.json", dist), "utf8"));

// Vite reports the packages that contributed modules to the finished build.
const inventory = {
  sha256: createHash("sha256").update(bundle).digest("hex"),
  packages: licenses.map(({ name, version, identifier }) => ({ name, version, license: identifier })),
};
let notices = "# Licenses\n\nThe app bundles dependencies that contain the following licenses:\n";
for (const { name, version, identifier, text } of licenses) {
  notices += `\n## ${name} - ${version}${identifier ? ` (${identifier})` : ""}\n`;
  if (text) notices += "\n" + text + "\n";
}

if (!check) await mkdir(generated, { recursive: true });
for (const [extension, data] of [
  [".js", bundle],
  [".license.md", Buffer.from(notices)],
  [".modules.json", Buffer.from(JSON.stringify(inventory, null, 2) + "\n")],
]) {
  const target = new URL(name + extension, generated);
  if (check) {
    if (!data.equals(await readFile(target))) {
      throw new Error(`The embedded ${name}${extension} is stale. Run npm run build in frontend/.`);
    }
  } else {
    await writeFile(target, data);
  }
}
