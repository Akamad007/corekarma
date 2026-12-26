#!/usr/bin/env python3
"""Exercise the actual consumer HTTP download handler in the disposable CPU demo."""
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


def check(sha, attempt, job):
    assert os.environ.get("COMPUTE_POOL_DISPOSABLE") == "yes"
    downloads = Path(os.environ["POOL_PEER_DIR"]) / "downloads"
    downloads.mkdir(mode=0o700, exist_ok=True)
    assert not (downloads / sha).exists(), "fresh result required"
    with tempfile.TemporaryDirectory() as tmp:
        session = Path(tmp) / "session"
        with session.open("xb") as stream:
            ui = subprocess.Popen(["compute-cli", "dashboard", "--port", "0"], stdout=stream)
        try:
            for _ in range(100):
                launcher = session.read_text()
                link = re.search(r"^Client dashboard: http://127\.0\.0\.1:(\d+)/$", launcher, re.M)
                code = re.search(r"^Client unlock code: ([0-9a-f]{64})$", launcher, re.M)
                if link and code:
                    break
                if ui.poll() is not None:
                    raise RuntimeError("dashboard exited before startup")
                time.sleep(0.1)
            else:
                raise RuntimeError("dashboard startup deadline elapsed")
            port = int(link[1])
            browser = {
                "X-Pool-Session": "1",
                "Sec-Fetch-Site": "same-origin",
                "Origin": f"http://127.0.0.1:{port}",
            }

            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            try:
                connection.request("POST", "/unlock-client",
                                   body=json.dumps({"code": code[1]}),
                                   headers={**browser, "Content-Type": "application/json"})
                unlocked = connection.getresponse()
                assert unlocked.status == 204
                cookie = unlocked.headers["Set-Cookie"]
                assert "; HttpOnly; SameSite=Strict; Path=/" in cookie
                browser["Cookie"] = cookie.split(";", 1)[0]
            finally:
                connection.close()

            def post(path):
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
                try:
                    c.request("POST", path, body=b"", headers=browser)
                    response = c.getresponse()
                    return response.status, response.headers, response.read(8192)
                finally:
                    c.close()

            def hold_upload():
                # HTTP 100 Continue confirms Axum has acquired the slot and polled
                # the body. Keep this authorized upload open on a separate socket.
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
                try:
                    c.putrequest("POST", "/input")
                    for name, value in browser.items():
                        c.putheader(name, value)
                    c.putheader("Content-Length", "2")
                    c.putheader("Expect", "100-continue")
                    c.endheaders()
                    with c.sock.makefile("rb") as interim:
                        assert interim.readline(128).split()[1] == b"100"
                        assert interim.readline(128) == b"\r\n"
                    return c
                except BaseException:
                    c.close()
                    raise

            path = f"/result/{sha}/{attempt}"
            upload = hold_upload()
            try:
                assert post(path)[0] == 429
                assert not (downloads / sha).exists()
            finally:
                upload.close()
            # Wait for the disconnected upload's slot to be released.
            deadline = time.monotonic() + 5
            with tempfile.NamedTemporaryFile(dir=downloads) as existing:
                existing.truncate(256 * 1024 * 1024)
                code, _, body = post(path)
                while code == 429 and time.monotonic() < deadline:
                    time.sleep(0.05)
                    code, _, body = post(path)
                problem = json.loads(body)
                assert (code, problem.get("code")) == (422, "result_save_failed"), (code, problem)
                assert not (downloads / sha).exists()
                status = json.loads(subprocess.check_output(["compute-cli", "status", job]))
                assert status["tasks"][0]["state"] == "awaiting_delivery"
            code, headers, body = post(path)
            assert code == 200 and headers.get_content_type() == "application/octet-stream"
            assert headers["Content-Disposition"] == "attachment; filename=result"
            assert (downloads / sha).read_bytes() == body
            result = json.loads(body)
            assert (result["lines"], result["words"], result["bytes"]) == (2, 3, 17)
            upload = hold_upload()
            try:
                assert post("/logout")[0] == 204
                cancelled = upload.getresponse()
                assert cancelled.status == 401
                cancelled.read()
            finally:
                upload.close()
            assert ui.wait(timeout=10) == 0
            print("Verified bounded concurrent transfers, disconnect retry, download quota, pending delivery, exact attachment bytes and logout during upload.")
        finally:
            if ui.poll() is None:
                ui.kill()
                ui.wait()


if __name__ == "__main__":
    check(*sys.argv[1:])
