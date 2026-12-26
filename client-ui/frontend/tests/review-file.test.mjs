import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { prepareBatch } from "../src/review-file.ts";

const counts = { total: 3, immediate: 1, one_time: 0, recurring: 1, invalid: [{ entry: 2 }] };
const signal = () => new AbortController().signal;

test("keeps the exact reviewed bytes and hash, including an integer beyond JS safe precision", async () => {
  const raw = '{ "budget": 9223372036854775807 }\n';
  const file = new File([raw], "jobs.json");
  let reviewed;
  const result = await prepareBatch(file, signal(), async bytes => {
    reviewed = bytes;
    return counts;
  });
  assert.equal(result.file, file);
  assert.equal(result.bytes, reviewed);
  assert.equal(await result.bytes.text(), raw);
  assert.equal(result.digest, createHash("sha256").update(raw).digest("hex"));
});

test("discards a completed review when the file was replaced in flight", async () => {
  const controller = new AbortController();
  const pending = Promise.withResolvers();
  const started = Promise.withResolvers();
  const reading = prepareBatch(new File(["{}"], "old.json"), controller.signal, () => {
    started.resolve();
    return pending.promise;
  });
  await started.promise;
  controller.abort();
  pending.resolve(counts);
  await assert.rejects(reading, { name: "AbortError" });
});

test("rejects oversized input before the review request", async () => {
  const file = new File([new Uint8Array(8 * 1024 * 1024 + 1)], "large.json");
  await assert.rejects(prepareBatch(file, signal(), () => assert.fail("unexpected request")), /8 MiB/);
});

test("rejects inconsistent counts before enabling spending confirmation", async () => {
  for (const change of [{ total: 2 }, { immediate: 1.5 }, { invalid: null }, { total: 201 }]) {
    await assert.rejects(prepareBatch(new File(["{}"], "batch.json"), signal(), async () => ({ ...counts, ...change })), /inconsistent review/);
  }
});
