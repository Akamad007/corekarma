#!/usr/bin/env python3
"""Check the regular-file bytes in a Docker runtime filesystem export."""
import argparse
import sys
import tarfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", help="expected application executable")
    parser.add_argument("max_mib", type=int, help="maximum uncompressed regular-file payload in MiB")
    parser.add_argument("--absent", action="append", default=[], metavar="PATH", help="reject a shipped path")
    args = parser.parse_args()
    limit = args.max_mib * 1024 * 1024
    executable = f"usr/local/bin/{args.binary}"
    forbidden = {path.lstrip("/") for path in args.absent}
    found = False
    size = 0
    try:
        with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as archive:
            for member in archive:
                path = member.name.removeprefix("./").strip("/")
                if path in forbidden:
                    sys.exit(f"Unexpected path in {args.binary} runtime: /{path}")
                if not member.isreg():
                    continue
                size += member.size
                if size > limit:
                    sys.exit(f"{args.binary} runtime exceeds {args.max_mib} MiB at {member.name}.")
                if path == executable:
                    found = member.size > 0
    except (OSError, tarfile.TarError) as error:
        sys.exit(f"Could not read the exported {args.binary} filesystem: {error}")
    if not found:
        sys.exit(f"The exported runtime is missing {executable}.")
    print(f"{args.binary} runtime file payload: {size} bytes (limit {args.max_mib} MiB)")


if __name__ == "__main__":
    main()
