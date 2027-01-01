#!/usr/bin/env python3
"""Collect notices from the platform dependency graph fixed in Cargo.lock."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser()
parser.add_argument("--target", default="x86_64-pc-windows-msvc")
parser.add_argument("--output", type=Path)
args = parser.parse_args()
metadata = json.loads(subprocess.check_output([
    "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", args.target,
], cwd=root))
active = {node["id"] for node in metadata["resolve"]["nodes"]}
output = []
license_texts = {}
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if package["id"] not in active or package["name"] in ("vk-fast", "vk-fast-core"):
        continue
    directory = Path(package["manifest_path"]).parent
    output += ["=" * 72, f"{package['name']} {package['version']}",
               f"License: {package.get('license') or 'see files'}",
               "Source: " + (package.get("repository") or f"https://crates.io/crates/{package['name']}/{package['version']}"), ""]
    files = set()
    if package.get("license_file"):
        files.add(directory / package["license_file"])
    for path in directory.iterdir():
        if path.is_file() and any(path.name.upper().startswith(prefix) for prefix in
                                 ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")):
            files.add(path)
    for path in sorted(files):
        if path.is_file() and path.stat().st_size < 1024 * 1024:
            content = path.read_text(errors="replace")
            digest = hashlib.sha256(content.encode()).hexdigest()
            label = f"{package['name']} {package['version']} / {path.name}"
            output += ["--- " + path.name + " ---"]
            if digest in license_texts:
                output += ["Identical license text is included above: " + license_texts[digest], ""]
            else:
                license_texts[digest] = label
                output += [content, ""]
# Code copied into src/ is not in Cargo.lock.
for name, license_id, source, path in [
    ("fastframe-scroll 0.15.2", "MIT", "https://github.com/crmne/fastframe",
     "docs/third-party/fastframe-scroll-LICENSE.txt"),
]:
    output += ["=" * 72, name, "License: " + license_id, "Source: " + source, "",
               "--- LICENSE ---", (root / path).read_text(encoding="utf-8"), ""]
destination = args.output or root / ("target/windows-third-party-licenses.txt" if "windows" in args.target else "target/linux-third-party-licenses.txt")
destination.parent.mkdir(parents=True, exist_ok=True)
destination.write_text("\n".join(output), encoding="utf-8")
print(destination)
