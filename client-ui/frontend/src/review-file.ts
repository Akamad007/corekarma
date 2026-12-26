import type { BatchReview } from "./batch-review";

export interface ReviewedFile {
  file: File;
  bytes: Blob;
  digest: string;
  result: BatchReview;
}

export type ReviewFile = (bytes: Blob, signal: AbortSignal) => Promise<BatchReview>;

export async function prepareBatch(file: File, signal: AbortSignal, review: ReviewFile): Promise<ReviewedFile> {
  signal.throwIfAborted();
  if (file.size > 8 * 1024 * 1024) throw new Error("The batch file must be 8 MiB or smaller.");
  const data = await file.arrayBuffer();
  signal.throwIfAborted();
  const bytes = new Blob([data], { type: "application/json" });
  const [result, hash] = await Promise.all([review(bytes, signal), crypto.subtle.digest("SHA-256", data)]);
  signal.throwIfAborted();

  const { total, immediate, one_time, recurring, invalid } = result;
  const counts = [total, immediate, one_time, recurring];
  if (counts.some(n => !Number.isSafeInteger(n) || n < 0 || n > 200) || total < 1
      || !Array.isArray(invalid) || total !== immediate + one_time + recurring + invalid.length) {
    throw new Error("The client returned an inconsistent review. Select the file again.");
  }
  const digest = Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("");
  return { file, bytes, digest, result };
}
