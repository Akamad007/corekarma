"""Approve the demo's signed hardware report through the normal admin console."""

import http.client
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit
from uuid import UUID


def approve(node, username, password):
    origin = os.environ["POOL_URL"]
    url = urlsplit(origin)
    if url.scheme != "https" or not url.hostname or origin != f"https://{url.netloc}":
        raise RuntimeError("Demo approval requires the coordinator's HTTPS origin")
    tls = ssl.create_default_context(cafile=os.environ["POOL_CA"])
    headers = {"Origin": origin, "X-Compute-Console": "1", "Content-Type": "application/json"}

    def request(path, data=None, timeout=5):
        conn = http.client.HTTPSConnection(url.hostname, url.port, context=tls, timeout=timeout)
        try:
            if data is None:
                conn.request("GET", path, headers=headers)
            else:
                conn.request("POST", path, json.dumps(data), headers)
            response = conn.getresponse()
            body = response.read(1_048_577)
            if len(body) > 1_048_576:
                raise RuntimeError(f"{path}: response exceeds the demo limit")
            payload = json.loads(body) if body and response.status == 200 else None
            return response.status, payload, response.getheader("Set-Cookie")
        except TimeoutError as error:
            raise RuntimeError(f"Demo request timed out for {path}") from error
        finally:
            conn.close()

    status, _, cookie = request(
        "/console/password-session", {"username": username, "password": password}, timeout=30,
    )
    if status != 204 or not cookie or not cookie.startswith("__Host-pool-console="):
        raise RuntimeError(f"Demo administrator sign-in failed (HTTP {status})")
    headers["Cookie"] = cookie.split(";", 1)[0]

    for _ in range(60):
        status, data, _ = request(f"/console/capacity?id={node}")
        if status != 200:
            raise RuntimeError(f"Demo machine lookup failed (HTTP {status})")
        for row in data["records"]:
            if row["provider"] == str(node):
                review = row["capacity_review"]
                review_state = review["review_state"]
                if review_state == "needs_review":
                    report_id = str(UUID(review["report_id"]))
                    status, result, _ = request(
                        f"/console/admin/providers/{node}/approve-capacity", {"report_id": report_id}
                    )
                    if status == 200 and result and result.get("approved") is True:
                        print(f"Approved signed capacity for demo machine {node}")
                        return
                    raise RuntimeError(f"Demo capacity approval failed (HTTP {status})")
                if review_state != "pending_report":
                    raise RuntimeError(f"Demo machine capacity is {review_state}")
                break
        time.sleep(2)
    raise RuntimeError(f"Demo machine {node} did not report capacity. Check the supervisor and agent logs.")


def main(node):
    if os.environ.get("COMPUTE_POOL_DISPOSABLE") != "yes":
        raise RuntimeError("Run capacity approval only inside the disposable demo VM")

    username = f"demo-approval-{secrets.token_hex(8)}"
    account = str(UUID(subprocess.check_output(["compute-server", "account", "--name", username], text=True).strip()))
    with TemporaryDirectory(prefix="pool-demo-approval-") as directory:
        password_file = Path(directory) / "password"
        command = ["compute-server", "console-password", "--account", account, "--password-file", str(password_file)]
        password = secrets.token_urlsafe(32)
        password_file.write_text(password + "\n", encoding="utf-8")
        try:
            subprocess.run([*command, "--admin"], check=True)
            approve(node, username, password)
        finally:
            # Rotate the credential, demote the fixture account, and revoke its sessions.
            password_file.write_text(secrets.token_urlsafe(32) + "\n", encoding="utf-8")
            subprocess.run(["compute-server", "account-access", account, "disabled", "--allow-adminless"], check=True)
        subprocess.run([*command, "--demote"], check=True)


if __name__ == "__main__":
    try:
        main(UUID(sys.argv[1]))
    except (KeyError, OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Demo capacity approval failed. {error}")
