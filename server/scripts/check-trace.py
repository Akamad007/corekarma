#!/usr/bin/env python3
"""Run the Rust verifier on a recorded trace and benign negative fixtures."""
import argparse
import copy
import json
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("directory", type=Path)
parser.add_argument("--cli", default="compute-cli")
args = parser.parse_args()
fixture = json.loads((args.directory / "trace.json").read_text())
keys = []
for role in ("server", "publisher", "supervisor", "consumer"):
    keys.extend([f"--{role}", str(args.directory / f"{role}.pub")])

with tempfile.TemporaryDirectory() as work:
    path = Path(work) / "trace.json"

    def check(data, accepted, name):
        path.write_text(json.dumps(data))
        proc = subprocess.run(
            [args.cli, "verify-trace", str(path), *keys], capture_output=True
        )
        if (proc.returncode == 0) != accepted:
            raise RuntimeError(f"unexpected verification outcome for {name}")
        return json.loads(proc.stdout) if accepted else None

    verified = check(fixture, True, "original")
    admissions = [r for r in fixture["transfers"] if r.get("source_admission")]
    assert set(verified["source_admissions_on_page"]) == {r["id"] for r in admissions}
    for row in admissions:
        altered = copy.deepcopy(fixture)
        origin = next(r for r in altered["transfers"] if r["id"] == row["id"])
        origin["source_report"] = origin["source_admission"]
        check(altered, False, "admission presented as a completed send")
        altered = copy.deepcopy(fixture)
        origin = next(r for r in altered["transfers"] if r["id"] == row["id"])
        origin["source_admission"]["transfer"] = "00000000-0000-0000-0000-000000000000"
        check(altered, False, "admission attached to another grant")
    page = copy.deepcopy(fixture)
    page["transfers"] = []
    check(page, True, "winning receipt remains verifiable on a later page")
    for field in ("permit", "receipt", "source", "observed_at"):
        altered = copy.deepcopy(page)
        del altered["accepted_delivery"][field]
        check(altered, False, f"missing {field}")
    for field, value in (("charge", 1 if page["summary"]["charge"] == 0 else 0), ("hold", "released"), ("status", "started")):
        altered = copy.deepcopy(page)
        altered["summary"][field] = value
        check(altered, False, f"changed {field}")
    if page["summary"]["tariff"]["meter"] == "cpu-v2" and page["summary"]["asset"]:
        altered = copy.deepcopy(page)
        altered["evidence"] = [r for r in altered["evidence"] if r["kind"] != "cpu-settlement"]
        check(altered, False, "missing signed carry")
        altered = copy.deepcopy(page)
        altered["summary"]["provider_account"] = "00000000-0000-0000-0000-000000000000"
        check(altered, False, "changed payee")
        for field in ("charge", "carry_in", "carry_out", "cpu_us"):
            altered = copy.deepcopy(page)
            proof = next(r["evidence"] for r in altered["evidence"] if r["kind"] == "cpu-settlement")
            body = json.loads(proof["payload"])
            body[field] += 1
            proof["payload"] = json.dumps(body, separators=(",", ":"), sort_keys=True)
            check(altered, False, f"changed signed {field}")
    late = copy.deepcopy(page)
    late["accepted_delivery"]["observed_at"] = "2100-01-01T00:00:00Z"
    check(late, False, "receipt outside permit lifetime")
    altered = copy.deepcopy(fixture)
    altered["evidence"].append(altered["evidence"][0])
    check(altered, False, "duplicate dispatch")
    altered = copy.deepcopy(fixture)
    altered["transfers"] += altered["transfers"][:1]
    check(altered, False, "duplicate transfer")
    altered = copy.deepcopy(fixture)
    altered["summary"]["execution_public"] = "00" * 32
    check(altered, False, "displayed supervisor key")
    # A view before acceptance retains the original signed dispatch and execution.
    pending = copy.deepcopy(fixture)
    pending["evidence"] = [r for r in pending["evidence"] if r["kind"] not in {"validation", "cpu-settlement"}]
    pending["summary"]["status"] = "awaiting_delivery"
    pending["accepted_delivery"] = None
    if pending["summary"]["asset"] is not None:
        pending["summary"].update(hold="held", charge=0)
        check(pending, True, "pending paid attempt with zero charge")
        altered = copy.deepcopy(pending)
        altered["summary"]["charge"] = 1
        check(altered, False, "charge before acceptance")
    for row in pending["transfers"]:
        if row["confirmation"] is not None:
            row["confirmation"]["observed_at"] = "2100-01-01T00:00:00Z"
    result = check(pending, True, "delayed receipts remain attributable")
    assert not result["confirmed_transfers_on_page"]
    assert set(result["outside_grant_transfers_on_page"]) == {
        t["id"] for t in pending["transfers"] if t["confirmation"] is not None
    }
print("Verified signed full and paginated delivery, settlement and late-receipt checks.")
