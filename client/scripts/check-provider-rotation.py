"""Discard a real rotation response on a newly enrolled, disposable provider."""

import argparse
import http.client
import ipaddress
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    parser.add_argument("identity", type=Path)
    args = parser.parse_args()
    if os.getenv("COMPUTE_POOL_DISPOSABLE") != "yes" or os.geteuid() == 0:
        parser.error("run as the disposable VM provider user only")
    directory = args.identity
    if any(
        (directory / name).exists()
        for name in ("rotation.pending", "identity.pem", "poller.lock")
    ):
        parser.error("expected a fresh, unused enrollment")

    url = urlsplit(os.environ["POOL_URL"])
    host = url.hostname
    if (
        url.scheme != "https"
        or not host
        or not (host == "localhost" or ipaddress.ip_address(host).is_private)
    ):
        parser.error("expected a private disposable coordinator")
    ca = os.environ["POOL_CA"]
    # Reserve a loopback port without listening. The real agent must persist
    # the pending key and request before its first connection fails.
    with socket.socket() as reserved:
        reserved.bind(("127.0.0.1", 0))
        offline = f"https://127.0.0.1:{reserved.getsockname()[1]}"
        result = subprocess.run(
            [args.agent, "rotate", directory],
            env={"POOL_URL": offline, "POOL_CA": ca},
            capture_output=True,
            timeout=30,
            check=False,
        )
    pending = directory / "rotation.pending"
    if not result.returncode or not pending.is_file():
        raise SystemExit("agent did not preserve the interrupted request")

    # Submit only the CSR. Never send the private key or log the response.
    csr = json.loads(pending.read_bytes())[1]
    context = ssl.create_default_context(cafile=ca)
    context.load_cert_chain(directory / "node.pem", directory / "node.key")
    connection = http.client.HTTPSConnection(
        host, url.port, context=context, timeout=10
    )
    try:
        connection.request(
            "POST",
            "/v1/node/rotate",
            json.dumps({"version": 4, "csr": csr}),
            {"Content-Type": "application/json"},
        )
        if connection.getresponse().status != 200:
            raise SystemExit("coordinator rejected the disposable rotation")
    finally:
        connection.close()
    print("Rotation committed. Start the poller to recover the lost response.")


if __name__ == "__main__":
    main()
