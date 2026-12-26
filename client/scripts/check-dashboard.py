#!/usr/bin/env python3
"""Exercise a disposable dashboard using a fresh, muted headless Firefox profile."""
import argparse
import json
import pathlib
import tempfile
import time
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.support.ui import WebDriverWait

parser=argparse.ArgumentParser()
parser.add_argument("--session-file",type=pathlib.Path,required=True)
parser.add_argument("--driver",required=True)
parser.add_argument("--firefox",required=True)
parser.add_argument("--screenshot",type=pathlib.Path,required=True)
args=parser.parse_args()
url=next(s for s in args.session_file.read_text().splitlines() if s.startswith("http://127.0.0.1:"))
root=pathlib.Path(__file__).resolve().parent.parent
with tempfile.TemporaryDirectory(prefix="compute-pool-firefox-") as tmp:
    options=webdriver.FirefoxOptions()
    options.binary_location=args.firefox
    options.add_argument("-headless")
    options.add_argument("-profile")
    options.add_argument(tmp)
    options.set_preference("media.volume_scale","0.0")
    options.set_preference("browser.download.folderList",2)
    options.set_preference("browser.download.dir",tmp)
    options.set_preference("browser.helperApps.neverAsk.saveToDisk","application/octet-stream")
    options.set_preference("browser.shell.checkDefaultBrowser",False)
    with webdriver.Firefox(service=Service(args.driver,log_output="/dev/null"),options=options) as browser:
        browser.set_window_size(1060,1150)
        browser.get(url)
        wait=WebDriverWait(browser,35)
        wait.until(lambda d: len(d.find_elements(By.CSS_SELECTOR,"#catalog option"))>0)
        browser.find_element(By.ID,"input").send_keys(str(root/"examples"/"input.txt"))
        browser.find_element(By.ID,"submit").click()
        wait.until(lambda d: '"job"' in d.find_element(By.ID,"confirmation").text)
        job=json.loads(browser.find_element(By.ID,"confirmation").text)["job"]
        for _ in range(25):
            browser.find_element(By.ID,"refresh").click()
            buttons=browser.find_elements(By.CSS_SELECTOR,"#jobs button")
            selected=next((b for b in buttons if job[:8] in b.text),None)
            if selected:
                selected.click()
            time.sleep(0.5)
            if browser.find_elements(By.CSS_SELECTOR,"#results button"):
                break
        browser.find_element(By.CSS_SELECTOR,"#results button").click()
        wait.until(lambda d: "Verified and saved" in d.find_element(By.ID,"message").text)
        wait.until(lambda d: (pathlib.Path(tmp)/"result-0").exists())
        plain=json.loads((pathlib.Path(tmp)/"result-0").read_text())
        assert plain["words"]==3 and plain["lines"]==2 and plain["bytes"]==17
        browser.execute_script("window.scrollTo(0,0)")
        assert browser.save_screenshot(str(args.screenshot))
        print(json.dumps({"job":job,"result":plain,"browser":"dedicated headless Firefox","download_verified":True}))
