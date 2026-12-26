#!/usr/bin/env python3
"""Exercise the hosted console using a local, disposable HTTPS coordinator."""
import argparse
from pathlib import Path
import tempfile
from urllib.parse import urlsplit

from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.support.ui import WebDriverWait

parser = argparse.ArgumentParser()
parser.add_argument("--url", required=True)
parser.add_argument("--token-file", type=Path, required=True)
parser.add_argument("--firefox", required=True)
parser.add_argument("--driver", required=True)
args = parser.parse_args()
origin = urlsplit(args.url)
if origin.scheme != "https" or origin.hostname not in ("localhost", "127.0.0.1") or origin.username or origin.password or origin.query or origin.fragment:
    parser.error("a disposable loopback HTTPS fixture is required")
with tempfile.TemporaryDirectory(prefix="pool-console-firefox-") as profile:
    options = webdriver.FirefoxOptions()
    options.binary_location = args.firefox
    options.add_argument("-headless")
    options.add_argument("-profile")
    options.add_argument(profile)
    options.set_preference("media.volume_scale", "0.0")
    options.set_preference("browser.shell.checkDefaultBrowser", False)
    options.accept_insecure_certs = True  # Fresh loopback-only test identity.
    with webdriver.Firefox(service=Service(args.driver, log_output="/dev/null"), options=options) as browser:
        wait = WebDriverWait(browser, 15)
        browser.get(args.url)
        field = browser.find_element(By.ID, "secret")
        field.send_keys(args.token_file.read_text().strip())
        browser.find_element(By.CSS_SELECTOR, "#login button").click()
        wait.until(lambda d: d.find_element(By.ID, "workspace").is_displayed())
        assert "Account" in browser.find_element(By.ID, "identity").text
        assert not browser.execute_script("return document.cookie.includes('__Host-pool-console')")
        browser.refresh()
        wait.until(lambda d: d.find_element(By.ID, "workspace").is_displayed())
        browser.find_element(By.ID, "logout").click()
        wait.until(lambda d: d.find_element(By.ID, "feedback").text == "Signed out.")
        browser.refresh()
        wait.until(lambda d: d.find_element(By.ID, "signin").is_displayed())
        code = browser.execute_async_script("const done=arguments[0];fetch('/console/overview',{headers:{'X-Compute-Console':'1'}}).then(r=>done(r.status));")
        assert code == 401, code
print("PASS Firefox sign-in, HTTP-only cookie, reload, sign-out and protected read after sign-out")
