#!/usr/bin/env python3
"""Use an isolated Firefox profile against a disposable loopback container."""
import argparse
from pathlib import Path
import tempfile
import re
from uuid import UUID

from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.support.ui import WebDriverWait

parser=argparse.ArgumentParser()
for name in ("launcher-output","token","ca","server","firefox","driver"):
    parser.add_argument("--"+name,required=True)
parser.add_argument("--paged-job", type=UUID, help="Fixture job with exactly 101 tasks")
parser.add_argument("--older-job", type=UUID, help="Job outside the newest 100 records")
parser.add_argument("--older-attempt", type=UUID, help="Usage receipt outside the newest 100 records")
parser.add_argument("--expect-peer-retry", action="store_true", help="Fixture has an intentionally invalid local peer configuration")
args=parser.parse_args()
output = Path(args.launcher_output).read_text()
url = "http://127.0.0.1:8787/"
code = re.search(r"^Client unlock code: ([0-9a-f]{64})$", output, re.MULTILINE)
if f"Client dashboard: {url}" not in output.splitlines() or not code:
    parser.error("expected the desktop launcher address and unlock code")
with tempfile.TemporaryDirectory(prefix="pool-desktop-firefox-") as profile:
    options=webdriver.FirefoxOptions()
    options.binary_location=args.firefox
    options.add_argument("-headless")
    options.add_argument("-profile")
    options.add_argument(profile)
    options.set_preference("media.volume_scale","0.0")
    options.set_preference("browser.shell.checkDefaultBrowser",False)
    with webdriver.Firefox(service=Service(args.driver,log_output="/dev/null"),options=options) as b:
        b.set_window_size(1280,800)
        b.get(url)
        wait=WebDriverWait(b,120)
        wait.until(lambda d: d.find_element(By.ID, "code").is_displayed())
        assert not b.execute_script("""
            return performance.getEntriesByType('resource').some(
                entry => new URL(entry.name).pathname === '/fflate-0.8.2.js');
        """), "the ZIP library must load only when collecting or rebuilding a ZIP"
        assert not b.find_element(By.ID, "url").is_displayed()
        assert b.find_element(By.ID, "step-unlock").get_attribute("aria-current") == "step"
        assert b.switch_to.active_element.get_attribute("id") == "code"
        b.find_element(By.ID, "code").send_keys(code.group(1))
        b.find_element(By.ID, "unlock-submit").click()
        wait.until(lambda d: d.find_element(By.ID, "url").is_displayed())
        assert b.current_url == url
        assert b.execute_script("return window.sessionStorage.getItem('pool-session')") is None
        assert any(cookie["httpOnly"] and cookie["sameSite"] == "Strict"
                   for cookie in b.get_cookies() if cookie["name"].startswith("pool-client-"))
        b.find_element(By.ID,"url").send_keys(args.server)
        b.find_element(By.ID,"ca").send_keys(str(Path(args.ca).resolve()))
        assert b.find_element(By.ID, "step-details").get_attribute("aria-current") == "step"
        token_field = b.find_element(By.ID, "token")
        token_field.send_keys("short")
        b.find_element(By.ID, "connect").click()
        wait.until(lambda d: token_field.get_attribute("aria-invalid") == "true")
        assert token_field.get_attribute("aria-errormessage") == "message"
        assert b.switch_to.active_element == token_field
        assert "64-character" in b.find_element(By.ID, "message").text
        token_field.clear()
        # Fail only this synthetic submission, then reconcile against the real local session.
        b.execute_script("""
          const live = window.fetch;
          window.fetch = (...args) => {
            if (args[0] !== "/setup") return live(...args);
            window.fetch = live;
            return Promise.reject(new TypeError("Fixture connection interrupted"));
          };
        """)
        token_field.send_keys("0" * 64)
        b.find_element(By.ID, "connect").click()
        wait.until(lambda d: d.switch_to.active_element.get_attribute("id") == "check-status")
        assert not b.find_element(By.ID, "connect").is_enabled()
        assert token_field.get_attribute("value") == ""
        b.find_element(By.ID, "check-status").click()
        wait.until(lambda d: d.switch_to.active_element.get_attribute("id") == "url")
        assert b.find_element(By.ID, "url").get_attribute("value") == args.server
        assert b.execute_script("return document.getElementById('ca').files.length") == 1
        token_field.send_keys("0" * 64)
        b.find_element(By.ID,"connect").click()
        wait.until(lambda d: d.find_element(By.ID,"token").get_attribute("aria-invalid") == "true")
        assert b.find_element(By.ID,"token").get_attribute("value") == ""
        assert b.find_element(By.ID,"url").get_attribute("value") == args.server
        assert "pool did not accept" in b.find_element(By.ID,"message").text
        b.find_element(By.ID,"token").send_keys(Path(args.token).read_text().strip())
        b.find_element(By.ID,"connect").click()
        if args.expect_peer_retry:
            wait.until(lambda d: d.find_element(By.ID,"connection-title").text == "Try connecting again")
            assert b.find_element(By.ID,"setup").is_displayed()
            assert b.find_element(By.ID,"token").get_attribute("value") == ""
            b.refresh()
            wait.until(lambda d: d.find_element(By.ID,"connection-title").text == "Try connecting again")
            assert b.find_element(By.ID,"setup").is_displayed()
            print("PASS peer startup failure keeps the authenticated setup page available after reload")
            raise SystemExit(0)
        def navigate(view):
            selector = f'[data-view="{view}"]'
            wait.until(lambda d: d.find_element(By.CSS_SELECTOR, selector).is_displayed())
            b.find_element(By.CSS_SELECTOR, selector).click()

        navigate("peer-health")
        wait.until(lambda d: d.find_element(By.ID,"peer-refresh").is_displayed())
        b.find_element(By.ID,"peer-refresh").click()
        wait.until(lambda d: "Local input policy:" in d.find_element(By.ID,"peer-status").text)
        assert "Transfers awaiting confirmation" in b.find_element(By.ID,"peer-metrics").text
        navigate("job-history")
        if args.paged_job is None:
            wait.until(lambda d: "No jobs have been submitted" in d.find_element(By.ID,"jobs").text)
        else:
            job = str(args.paged_job)[:8]
            wait.until(lambda d: d.find_element(By.XPATH, f'//*[@id="jobs"]/button[contains(., "{job}")]')).click()
            rows = "#detail > p"
            next_tasks = '//button[text()="Next tasks"]'
            previous_tasks = '//button[text()="Previous tasks"]'
            wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, rows)) == 100)
            b.find_element(By.XPATH, next_tasks).click()
            wait.until(lambda d: "Task 101 ·" in d.find_element(By.ID, "detail").text)
            assert len(b.find_elements(By.CSS_SELECTOR, rows)) == 1
            assert not b.find_elements(By.XPATH, next_tasks)
            b.find_element(By.XPATH, previous_tasks).click()
            wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR, rows)) == 100)
            print("PASS live task pagination through desktop container and coordinator")
        if args.older_job is not None:
            job = str(args.older_job)[:8]
            assert job not in b.find_element(By.ID, "jobs").text
            wait.until(lambda d: d.find_element(By.XPATH, '//button[text()="Older jobs"]')).click()
            wait.until(lambda d: job in d.find_element(By.ID, "jobs").text)
            b.find_element(By.XPATH, '//button[text()="Newer jobs"]').click()
            wait.until(lambda d: job not in d.find_element(By.ID, "jobs").text)
            print("PASS live job history reached a record older than the first page")
        if args.older_attempt is not None:
            navigate("account-usage")
            attempt = str(args.older_attempt)
            assert attempt not in b.find_element(By.ID, "usage").text
            wait.until(lambda d: d.find_element(By.XPATH, '//button[text()="Older usage"]')).click()
            wait.until(lambda d: attempt in d.find_element(By.ID, "usage").text)
            b.find_element(By.XPATH, '//button[text()="Newer usage"]').click()
            wait.until(lambda d: attempt not in d.find_element(By.ID, "usage").text)
            print("PASS live usage history reached a receipt older than the first page")
        b.find_element(By.ID,"signout").click()
        wait.until(lambda d: "Session ended" in d.find_element(By.TAG_NAME,"main").text)
print("PASS real browser pairing, coordinator authentication, local peer health, tenant history and end session")
