"""Connect two test executables over private control pipes. See CONTRIBUTING.md."""

import argparse
import asyncio
import ipaddress
import os
from pathlib import Path
import re
import subprocess
import sys

FRAME_PREFIX = b"POOL_FRAME "
MAX_FRAME = 16 * 1024
# Size maps to the exact number of independently encrypted results.
RESULTS = {32: 5, 1024: 129}
SUMMARY = (
    rb"resumed_bytes=\d+ first_result_bytes=\d+",
    rb"admissions=%d source_reports=\d+ unconfirmed_starts=\d+",
    rb"verified_plaintext=%d ciphertext=\d+ chunks=\d+ receipts=%d elapsed_ms=\d+",
)
NETWORKS = tuple(
    map(ipaddress.ip_network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"))
)


def private_ip(value):
    ip = ipaddress.IPv4Address(value)
    if not any(ip in network for network in NETWORKS):
        raise argparse.ArgumentTypeError("Use a private RFC 1918 address")
    return str(ip)


async def launch(args, wrapper, role, bind, other):
    # Wrappers execute one fixed test binary on their own host. Arguments
    # contain only constrained IP literals, fixed switches and labels.
    if args.loopback_relay:
        # The wrapper appends env POOL_RELAY_CA=/absolute/path on its own host.
        route = (
            "POOL_SOAK_RELAY=loopback",
            "POOL_NETWORK_SCOPE=operator-routes",
            "POOL_PEER_BIND=127.0.0.1:0",
            "POOL_ALLOWED_PRIVATE_PEERS=",
            "POOL_RELAY_URL=https://pool-relay.invalid:19182",
            "POOL_RELAY_IPS=127.0.0.1",
        )
    else:
        port = 49152 if role == "sender" else 0
        route = (
            "POOL_NETWORK_SCOPE=private-lan",
            f"POOL_PEER_BIND={bind}:{port}",
            f"POOL_ALLOWED_PRIVATE_PEERS={bind},{other}",
        )
    return await asyncio.create_subprocess_exec(
        str(wrapper.resolve(strict=True)),
        "timeout",
        "-k",
        "2",
        str(args.deadline),
        "env",
        "-i",
        "PATH=/usr/bin:/bin",
        *route,
        "POOL_PUBLIC_PEERS=deny",
        f"POOL_SOAK_ROLE={role}",
        f"POOL_SOAK_MIB={args.mib}",
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        limit=MAX_FRAME,
    )


class PairFailure(Exception):
    """Safe test phase and counters only."""


async def forward(args, role, source, target):
    count = RESULTS[args.mib]
    # Two announcements, one interrupted attempt, and one frame per result.
    expected = count + 3
    patterns = (
        SUMMARY[0],
        SUMMARY[1] % (count + 1),
        SUMMARY[2] % (args.mib << 20, count),
    )
    frames = 0
    summaries = []
    while line := await source.stdout.readline():
        if line.startswith(FRAME_PREFIX):
            frames += 1
            if frames > expected or len(line) > MAX_FRAME or not line.endswith(b"\n"):
                raise PairFailure("Control stream exceeded its bound")
            target.stdin.write(line[len(FRAME_PREFIX) :])
            await target.stdin.drain()
        elif (
            role == "sender"
            and len(summaries) < len(patterns)
            and re.fullmatch(patterns[len(summaries)], line.strip())
        ):
            summaries.append(line.strip().decode("ascii"))
    code = await source.wait()
    if code or frames != expected:
        hint = "Check the test binary, wrapper and local bind address."
        if frames == 1 and role == "receiver" and args.loopback_relay:
            hint = "Check both loopback tunnels, TLS trust, relay readiness and clocks."
        elif frames == 1 and role == "receiver":
            hint = (
                "First pickup failed. Check private UDP 49152, both IP pins and clocks."
            )
        elif frames:
            hint = (
                "Check private routes and both clients' available temporary disk space."
            )
        raise PairFailure(
            f"{role} exited with status {code} after {frames} control frames. {hint}"
        )
    return summaries


async def exercise(args):
    children = []
    try:
        sender = await launch(args, args.sender, "sender", args.source, args.return_ip)
        children.append(sender)
        receiver = await launch(args, args.receiver, "receiver", args.bind, args.source)
        children.append(receiver)
        reports, _ = await asyncio.gather(
            forward(args, "sender", sender, receiver),
            forward(args, "receiver", receiver, sender),
        )
        if len(reports) != 3:
            raise PairFailure("Missing sender verification summary")
        print(*reports, sep="\n")
    finally:
        for child in children:
            child.stdin.close()
            if child.returncode is None:
                try:
                    child.kill()
                except ProcessLookupError:
                    pass
        await asyncio.gather(*(child.wait() for child in children))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--sender", type=Path, required=True, help="trusted sender wrapper"
    )
    parser.add_argument(
        "--receiver", type=Path, required=True, help="trusted receiver wrapper"
    )
    parser.add_argument("--source", type=private_ip, help="sender LAN IP")
    parser.add_argument(
        "--return-ip", type=private_ip, help="receiver IP seen by sender"
    )
    parser.add_argument("--bind", type=private_ip, help="receiver local interface IP")
    parser.add_argument("--mib", type=int, choices=RESULTS, default=32)
    parser.add_argument(
        "--loopback-relay",
        action="store_true",
        help="use only the pinned TLS fixture on 127.0.0.1:19182 on both hosts",
    )
    args = parser.parse_args()
    args.deadline = 180 if args.mib == 32 else 900
    addresses = (args.source, args.return_ip, args.bind)
    if args.loopback_relay:
        if any(addresses):
            parser.error("Loopback relay excludes direct addresses")
    elif not all(addresses):
        parser.error("Direct mode requires --source, --return-ip and --bind")
    elif args.source in (args.bind, args.return_ip):
        parser.error("Test requires two distinct hosts")
    os.umask(0o077)
    try:
        asyncio.run(run(args))
    except PairFailure as error:
        print(error, file=sys.stderr)
        return 1
    except (OSError, ValueError, RuntimeError, asyncio.TimeoutError) as error:
        print(
            f"Peer pair failed ({type(error).__name__}). Check wrappers, clocks and test routes.",
            file=sys.stderr,
        )
        return 1
    return 0


async def run(args):
    await asyncio.wait_for(exercise(args), args.deadline + 5)


if __name__ == "__main__":
    sys.exit(main())
