#!/usr/bin/env python3
"""Collect supplied license texts for locked Cargo packages into the desktop release."""
import json
import sys
import zipfile
from pathlib import Path
from cargo_notices import cargo_notices
from sbom import FFLATE_LICENSE, UNLOCK_LICENSE

meta, arm, rust_docs, output = map(Path, sys.argv[1:])
packages = {p["id"]:p for file in (meta,arm) for p in json.loads(file.read_text())["packages"]}
with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED, strict_timestamps=False) as out:
    records = []
    for pkg in packages.values():
        names=[]
        for relative, file in cargo_notices(pkg):
            name=f'{pkg["name"]}-{pkg["version"]}/{relative}'
            out.write(file,name)
            names.append(name)
        records.append({"package":pkg["name"],"version":pkg["version"],"declared_license":pkg.get("license"),"supplied_notices":names})
    license_name = "fflate-0.8.2/LICENSE"
    out.write(FFLATE_LICENSE, license_name)
    out.write(UNLOCK_LICENSE, "frontend/LICENSES.md")
    records.append({"package":"fflate","version":"0.8.2","declared_license":"MIT","supplied_notices":[license_name]})
    out.writestr("packages.json",json.dumps(records,indent=2))
    out.write(rust_docs/"COPYRIGHT-library.html","rust-toolchain/COPYRIGHT-library.html")
    for file in sorted((rust_docs/"licenses").iterdir()):
        if file.is_file():
            out.write(file,"rust-toolchain/licenses/"+file.name)
