#!/usr/bin/env python3
"""Run both UI journeys against a disposable loopback demo and a private Firefox profile."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


SCRIPTS = Path(__file__).resolve().parent


@contextmanager
def listening_process(command, log, announcement):
    with log.open("wb") as output:
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=output, stderr=output)
        try:
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                if process.poll() is not None:
                    raise RuntimeError(f"{command[0]} exited with status {process.returncode} during startup")
                match = re.search(announcement, log.read_text(errors="replace"))
                if match:
                    yield match[1]
                    return
                time.sleep(0.1)
            raise RuntimeError(f"{command[0]} did not announce a loopback port within 25 seconds")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, default=SCRIPTS.parent.parent / "client")
    parser.add_argument("--firefox", default=os.environ.get("FIREFOX_BIN", "firefox"))
    parser.add_argument("--node", default="node")
    focus = parser.add_mutually_exclusive_group()
    focus.add_argument("--automation", action="store_true", help="only test desktop MCP configuration")
    focus.add_argument("--database", action="store_true", help="only test database administration")
    focus.add_argument("--containment", action="store_true", help="only test administrator incident response")
    focus.add_argument("--client-tokens", action="store_true", help="only test customer token management")
    focus.add_argument("--browser-sessions", action="store_true", help="only test browser session management")
    parser.add_argument("--screenshots", type=Path, help="save synthetic screenshots to this directory")
    args = parser.parse_args()
    if not (args.client / "crates/compute-client/src/ui/index.html").is_file():
        parser.error("Pass --client with the matching CoreKarma client checkout")
    for program in (args.firefox, args.node):
        if not shutil.which(program):
            parser.error(f"Executable unavailable: {program}")
    with tempfile.TemporaryDirectory(prefix="compute-pool-firefox-") as tmp:
        scratch = Path(tmp)
        profile = scratch / "profile"
        profile.mkdir(mode=0o700)
        (profile / "user.js").write_text('user_pref("media.volume_scale", "0.0");\n')
        demo = [args.node, SCRIPTS / "ui-demo.mjs", args.client.resolve(), "0"]
        firefox = [args.firefox, "--headless", "--no-remote", "--profile", profile,
                   "--remote-debugging-port", "0", "about:blank"]
        with listening_process(demo, scratch / "demo.log", r"Demo only: http://127\.0\.0\.1:(\d+)/") as http:
            with listening_process(firefox, scratch / "browser.log", r"BiDi listening on ws://127\.0\.0\.1:(\d+)") as bidi:
                artifacts = args.screenshots.resolve() if args.screenshots else scratch / "downloads"
                command = [args.node, SCRIPTS / "ui-smoke.mjs", f"http://127.0.0.1:{http}", bidi, artifacts]
                if args.automation:
                    command.append("--automation")
                if args.database:
                    command.append("--database")
                if args.containment:
                    command.append("--containment")
                if args.client_tokens:
                    command.append("--client-tokens")
                if args.browser_sessions:
                    command.append("--browser-sessions")
                if not args.screenshots:
                    command.append("--no-screenshots")
                subprocess.run(command, check=True, timeout=450)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error))
