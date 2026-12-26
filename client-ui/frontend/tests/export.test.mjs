import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const sync = fileURLToPath(new URL("../../scripts/sync-embedded.sh", import.meta.url));
const shell = { skip: process.platform === "win32" && "Export requires a POSIX shell" };

// Exercise the real manifests and exporter without touching a sibling checkout.
async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), "pool-ui-export-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const backend = join(root, "backend checkout");
  const snapshots = ["crates/compute-client/src/ui", "crates/compute-protocol/web"];
  for (const dir of ["frontend", ...snapshots]) await mkdir(join(backend, dir), { recursive: true });
  await writeFile(join(backend, "crates/compute-client/Cargo.toml"), "");

  const run = (...args) => spawnSync("sh", [sync, ...args, backend], { encoding: "utf8" });
  return {root, backend, snapshots, run};
}

test("export checks every embedded asset and detects stale snapshots", shell, async t => {
  const {root, backend, snapshots, run} = await fixture(t);
  for (const args of [[], ["--check"]]) {
    const result = run(...args);
    assert.equal(result.status, 0, result.stderr + result.stdout);
  }
  const hashes = await readFile(join(backend, "frontend/embedded.sha256"), "utf8");
  assert.match(hashes, /^[a-f0-9]{64}  frontend\/package-lock\.json$/m);
  for (const dir of snapshots) assert.ok(hashes.includes("  " + dir + "/"));
  const index = join(backend, snapshots[0], "index.html");
  await writeFile(index, "stale");
  assert.equal(run("--check").status, 1);
  assert.equal(await readFile(index, "utf8"), "stale");

  // A linked backend directory must be rejected before any snapshot is written.
  const metadata = join(backend, "frontend");
  const elsewhere = join(root, "outside");
  await rename(metadata, elsewhere);
  await symlink(elsewhere, metadata);
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /symbolic link/);
  assert.equal(await readFile(index, "utf8"), "stale");
});

test("unexpected destinations stop export before any snapshot or metadata changes", shell, async t => {
  const {root, backend, snapshots, run} = await fixture(t);
  const initial = run();
  assert.equal(initial.status, 0, initial.stderr + initial.stdout);
  const watched = [snapshots[0] + "/index.html", "frontend/embedded.sha256", "frontend/package-lock.json"];
  for (const name of watched) await writeFile(join(backend, name), "unchanged");

  // In the client, only the second snapshot is blocked. Neither may change.
  const target = join(backend, snapshots.at(-1));
  async function refused(pattern) {
    for (const args of [[], ["--check"]]) {
      const result = run(...args);
      assert.equal(result.status, 1);
      assert.match(result.stderr, pattern);
      for (const name of watched) assert.equal(await readFile(join(backend, name), "utf8"), "unchanged");
    }
  }

  const extra = join(target, ".retired bundle\n.js");
  await writeFile(extra, "local edits");
  await refused(/Unexpected UI destination entry/);
  assert.equal(await readFile(extra, "utf8"), "local edits");
  await rm(extra);
  await symlink(join(root, "missing"), extra);
  await refused(/symbolic link/);
  await rm(extra);
  await mkdir(extra);
  await refused(/Unexpected UI destination entry/);
  await rm(extra, {recursive:true});

  const blocked = join(backend, "frontend/embedded.sha256");
  await rename(blocked, blocked + ".saved");
  await mkdir(blocked);
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /regular file/);
  assert.equal(await readFile(join(backend, watched[0]), "utf8"), "unchanged");
});
