#!/usr/bin/env python3
"""Exercise the real desktop assets in Firefox against a loopback HTTP fixture."""
import argparse
import hashlib
import json
import mimetypes
import pathlib
import tempfile
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.support.ui import WebDriverWait


ASSETS = pathlib.Path(__file__).resolve().parents[1] / "crates/compute-client/src/ui"
template = {"kind": "line-stats", "version": 1, "timeout_s": 60, "max": {
    "cpu_millis": 1000, "ram_mib": 256, "scratch_mib": 8, "gpus": 0}, "output_bytes": 256}
slow_job, fast_job = str(uuid.uuid4()), str(uuid.uuid4())
task_cursor = str(uuid.uuid4())
archive_jobs = [{"job": str(uuid.uuid4()), "template": f"Archived job {i}"} for i in range(101)]
archive_usage = [{"attempt": str(uuid.uuid4()), "cpu_us": i, "charge": i} for i in range(101)]


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def respond(self, value, status=200, mime="application/json"):
        data = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        static = {"/": "index.html", "/app.js": "app.js", "/app.css": "app.css"}
        if self.path in static:
            file = ASSETS / static[self.path]
            return self.respond(file.read_bytes(), mime=mimetypes.guess_type(file)[0])
        if self.path == "/api":
            if self.server.history_unavailable:
                return self.respond("History temporarily unavailable", 503)
            jobs = [{"job": j, "template": name} for j, name in
                    [(slow_job, "first"), (fast_job, "second")]]
            if self.server.archive:
                jobs = archive_jobs[:100]
            return self.respond({"catalog": [{"payload": json.dumps(template)}],
                                 "jobs": jobs, "balances": [{"balance": 23}],
                                 "usage": archive_usage[:100] if self.server.archive else []})
        path = urlsplit(self.path)
        if path.path in ("/jobs", "/usage") and self.server.archive:
            rows, key = (archive_jobs, "job") if path.path == "/jobs" else (archive_usage, "attempt")
            if not path.query:
                return self.respond(rows[:100])
            if parse_qs(path.query) == {"after": [rows[99][key]]}:
                return self.respond(rows[100:])
            return self.respond("unexpected continuation", 400)
        if self.path.startswith("/job/"):
            first = path.path.endswith(slow_job)
            if first and self.server.delay_detail:
                self.server.detail_requested.set()
                assert self.server.detail_release.wait(10)
            last_page = parse_qs(path.query).get("after") == [task_cursor]
            return self.respond({
                "tasks": [{"shard": 100 if last_page else 0, "state": "first" if first else "second",
                           "attempt": "attempt", "output_sha256": "fixture"}],
                "next_after": None if first or last_page else task_cursor,
            })
        self.respond("unknown fixture route", 404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/input":
            self.server.imports += 1
            self.server.import_requested.set()
            assert self.server.import_release.wait(10)
            return self.respond({"sha256": hashlib.sha256(body).hexdigest()})
        if self.path == "/preview":
            self.server.previews += 1
            return self.respond(["2030-01-01T00:00:00Z"])
        if self.path.startswith("/result/"):
            if self.server.delay_result:
                self.server.result_requested.set()
                assert self.server.result_release.wait(10)
            return self.respond(b'{"demo":"first output"}', mime="application/octet-stream")
        if self.path == "/submit":
            data = json.loads(body)
            key = str(uuid.UUID(data.pop("request_id")))
            self.server.requests.append(key)
            previous, result = self.server.records.setdefault(
                key, (data, {"job" if data["timing"]["kind"] == "immediate" else "schedule": str(uuid.uuid4())}))
            assert data == previous
            if self.server.lose_response:
                self.server.lose_response = False
                return self.respond("Response unavailable", 503)
            return self.respond(result)
        self.respond("unknown fixture route", 404)


def exercise(browser, fixture, scratch):
    wait = WebDriverWait(browser, 10)
    def element(name):
        return browser.find_element(By.ID, name)
    def click(id_):
        element(id_).click()
    def double_submit():
        browser.execute_script('const b=document.getElementById("submit"); b.click(); b.click();')

    browser.get(f"http://127.0.0.1:{fixture.server_port}/")
    wait.until(lambda _: element("job").get_property("value"))
    file = scratch / "input.txt"
    file.write_text("desktop regression example")
    element("input").send_keys(str(file))
    double_submit()
    assert fixture.import_requested.wait(5)
    assert not element("submit").is_enabled() and not element("job").is_enabled()
    fixture.import_release.set()
    wait.until(lambda _: "Response unavailable" in element("message").text)
    assert fixture.imports == len(fixture.records) == len(fixture.requests) == 1

    # A reload drops the page's memory after an ambiguous commit. Repeat the same draft.
    browser.refresh()
    wait.until(lambda _: element("job").get_property("value"))
    element("input").send_keys(str(file))
    # Formatting and member order, including nested objects, do not create a new intent.
    browser.execute_script("""
        const field = document.getElementById("job");
        const reverse = obj => Object.fromEntries(Object.entries(obj).reverse());
        const draft = reverse(JSON.parse(field.value));
        draft.resources = reverse(draft.resources);
        field.value = JSON.stringify(draft);
    """)
    fixture.history_unavailable = True
    double_submit()
    wait.until(lambda _: "History temporarily unavailable" in element("message").text)
    accepted = json.loads(element("confirmation").text)
    assert accepted == fixture.records[fixture.requests[0]][1]
    assert len(fixture.requests) == 2 and len(set(fixture.requests)) == 1
    assert len(fixture.records) == 1 and not element("submit").is_displayed()
    fixture.history_unavailable = False
    click("refresh")
    wait.until(lambda _: len(browser.find_elements(By.CSS_SELECTOR, "#jobs button")) == 2)
    assert json.loads(element("confirmation").text) == accepted

    click("another")
    double_submit()
    wait.until(lambda _: element("another").is_displayed() and element("another").is_enabled())
    assert len(fixture.requests) == 3 and len(fixture.records) == 2
    assert json.loads(element("confirmation").text) != accepted
    click("another")
    browser.execute_script('const t=document.getElementById("timing");t.value="cron";t.onchange()')
    double_submit()
    wait.until(lambda _: element("submit").text == "Save schedule" and element("submit").is_enabled())
    assert fixture.previews == 1 and len(fixture.records) == 2
    element("zone").clear()
    element("zone").send_keys("Etc/UTC")
    assert not element("dates").is_displayed()
    double_submit()
    wait.until(lambda _: element("submit").text == "Save schedule" and element("submit").is_enabled())
    double_submit()
    wait.until(lambda _: "schedule" in element("confirmation").text and element("another").is_enabled())
    assert fixture.previews == 2 and len(fixture.records) == 3 and len(fixture.requests) == 4

    first, second = browser.find_elements(By.CSS_SELECTOR, "#jobs button")
    first.click()
    wait.until(lambda _: "first" in element("detail").text)
    browser.find_element(By.CSS_SELECTOR, "#results button").click()
    wait.until(lambda _: "first output" in element("output").text)
    fixture.delay_detail = True
    # Save the actual button handler's promise so the final assertion waits for its DOM updates.
    browser.execute_script("window.previousView = document.querySelector('#jobs button').onclick()")
    assert fixture.detail_requested.wait(5)
    assert not element("output").is_displayed() and not element("results").text
    second.click()
    wait.until(lambda _: "second" in element("detail").text)
    fixture.detail_release.set()
    browser.execute_async_script("window.previousView.then(arguments[0])")
    assert "second" in element("detail").text and element("output").get_property("textContent") == ""

    fixture.delay_detail = False
    first.click()
    wait.until(lambda _: "first" in element("detail").text)
    fixture.delay_result = True
    browser.execute_script("window.previousDownload = document.querySelector('#results button').onclick()")
    assert fixture.result_requested.wait(5)
    second.click()
    wait.until(lambda _: "second" in element("detail").text)
    fixture.result_release.set()
    browser.execute_async_script("window.previousDownload.then(arguments[0])")
    assert "second" in element("detail").text and element("output").get_property("textContent") == ""

    fixture.delay_result = False
    browser.find_element(By.XPATH, '//button[text()="Next tasks"]').click()
    wait.until(lambda _: "Task 101" in element("detail").text)
    assert "Next tasks" not in element("detail").text
    assert "task 101" in element("results").text
    browser.execute_async_script("document.querySelector('#results button').onclick().then(arguments[0])")
    assert "Task 101" in element("detail").text and element("output").is_displayed()
    browser.find_element(By.XPATH, '//button[text()="Previous tasks"]').click()
    wait.until(lambda _: "Task 1 ·" in element("detail").text)
    assert not element("output").is_displayed()

    fixture.archive = True
    click("refresh")
    def named_button(text):
        return browser.find_element(By.XPATH, f'//button[text()="{text}"]')
    wait.until(lambda _: named_button("Older jobs")).click()
    wait.until(lambda _: "Archived job 100" in element("jobs").text)
    assert "Older jobs" not in element("jobs-pages").text
    named_button("Newer jobs").click()
    wait.until(lambda _: len(browser.find_elements(By.CSS_SELECTOR, "#jobs button")) == 100)
    named_button("Older usage").click()
    wait.until(lambda _: json.loads(element("usage").text) == archive_usage[100:])
    assert json.loads(element("balances").text) == [{"balance": 23}]
    assert "Older usage" not in element("usage-pages").text
    named_button("Newer usage").click()
    wait.until(lambda _: json.loads(element("usage").text) == archive_usage[:100])


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--firefox", required=True)
    p.add_argument("--driver", required=True)
    args = p.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as fixture:
        fixture.import_requested, fixture.import_release = threading.Event(), threading.Event()
        fixture.detail_requested, fixture.detail_release = threading.Event(), threading.Event()
        fixture.result_requested, fixture.result_release = threading.Event(), threading.Event()
        fixture.records, fixture.requests = {}, []
        fixture.previews = fixture.imports = 0
        fixture.archive = False
        fixture.history_unavailable = fixture.delay_detail = fixture.delay_result = False
        fixture.lose_response = True
        thread = threading.Thread(target=fixture.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="compute-ui-test-") as tmp:
                options = webdriver.FirefoxOptions()
                options.binary_location = args.firefox
                options.add_argument("-headless")
                options.set_preference("media.volume_scale", "0.0")
                options.set_preference("browser.download.folderList", 2)
                options.set_preference("browser.download.dir", tmp)
                options.set_preference("browser.helperApps.neverAsk.saveToDisk", "application/octet-stream")
                with webdriver.Firefox(service=Service(args.driver, log_output="/dev/null"), options=options) as browser:
                    exercise(browser, fixture, pathlib.Path(tmp))
        finally:
            fixture.import_release.set()
            fixture.detail_release.set()
            fixture.result_release.set()
            fixture.shutdown()
            thread.join()
    print("PASS Firefox submission retries, schedule preview, selection ordering and task, job and usage paging (HTTP fixture)")


if __name__ == "__main__":
    main()
