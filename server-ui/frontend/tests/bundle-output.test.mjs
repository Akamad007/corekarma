import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test("embedding and reproducibility checks enforce the Vite output contract", async t => {
  const root = await mkdtemp(join(tmpdir(), "compute-pool-frontend-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const frontend = join(root, "frontend");
  const dist = join(frontend, "dist");
  const script = join(frontend, "sync-bundle.mjs");
  await mkdir(dist, { recursive: true });
  await copyFile(new URL("../sync-bundle.mjs", import.meta.url), script);
  await writeFile(join(dist, "server-signin.js"), "export {};");
  const inventory = join(dist, "server-signin.licenses.json");
  await writeFile(inventory, "[]");

  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  const entry = join(dist, "server-signin.js");
  await writeFile(entry, Buffer.alloc(256 * 1024 + 1));
  for (const args of [[], ["--check"]]) {
    const result = run(...args);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /262145 bytes \(budget 262144\)/);
  }
  await writeFile(entry, Buffer.alloc(256 * 1024));
  for (const args of [[], ["--check"]]) {
    const result = run(...args);
    assert.equal(result.status, 0, result.stderr);
  }

  for (const extra of ["extra-chunk.js", "style.css", "server-signin.js.map", "assets/extra.js"]) {
    const assetDir = join(dist, "assets");
    if (extra.includes("/")) await mkdir(assetDir);
    await writeFile(join(dist, extra), "");
    for (const args of [[], ["--check"]]) {
      const result = run(...args);
      assert.equal(result.status, 1);
      assert.ok(result.stderr.includes("Unexpected Vite output: " + extra.split("/")[0]), result.stderr);
    }
    await rm(extra.includes("/") ? assetDir : join(dist, extra), { recursive: true });
  }

  await rm(inventory);
  const missing = run("--check");
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /Missing Vite output: server-signin\.licenses\.json/);
});
