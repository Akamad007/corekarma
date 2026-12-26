#!/usr/bin/env python3
"""Count uncompressed layer bytes from docker image save, including overwritten files."""

import argparse
import gzip
import hashlib
import json
import re
import sys
import tarfile


def layer_bytes(stream, diff_ids, limit):
    if not isinstance(diff_ids, list) or not diff_ids or not all(
        isinstance(digest, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", digest)
        for digest in diff_ids
    ):
        raise ValueError("expected layer identities from Docker image inspect")
    sizes = {}
    with tarfile.open(fileobj=stream, mode="r|") as archive:
        for member in archive:
            # Classic Docker stores raw layer.tar entries. The containerd store
            # writes content-addressed OCI blobs in arbitrary order.
            path = member.name.removeprefix("./")
            if not member.isreg() or not re.fullmatch(
                r"(?:[0-9a-f]{64}/layer\.tar|blobs/sha256/[0-9a-f]{64})", path
            ):
                continue
            with archive.extractfile(member) as blob:
                source = gzip.GzipFile(fileobj=blob) if blob.peek(2)[:2] == b"\x1f\x8b" else blob
                with source:
                    digest = hashlib.sha256()
                    size = 0
                    while block := source.read(256 * 1024):
                        size += len(block)
                        if size > limit:
                            raise ValueError("individual uncompressed blob exceeds layer budget")
                        digest.update(block)
                    sizes["sha256:" + digest.hexdigest()] = size
    if set(diff_ids) - sizes.keys():
        raise ValueError("archive missing a verified uncompressed layer of the inspected image")
    total = sum(sizes[digest] for digest in diff_ids)
    if total > limit:
        raise ValueError(f"image layers total {total} bytes, exceeding {limit} bytes")
    return total


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("diff_ids", help="JSON RootFS.Layers from image inspect")
    parser.add_argument("max_mib", type=int)
    args = parser.parse_args()
    try:
        total = layer_bytes(sys.stdin.buffer, json.loads(args.diff_ids), args.max_mib * 1024**2)
        # Let docker save finish writing its tar padding before closing the pipe.
        while sys.stdin.buffer.read(64 * 1024):
            pass
    except (EOFError, OSError, ValueError, tarfile.TarError) as error:
        sys.exit(f"{args.binary} layer verification failed: {error}")
    print(f"{args.binary} uncompressed image layers: {total} bytes (limit {args.max_mib} MiB)")


if __name__ == "__main__":
    main()
