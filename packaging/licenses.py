"""Print the licences of the libraries that end up in the programs."""

import collections
import json
import pathlib
import subprocess
import sys

target = sys.argv[1]
command = ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target]
packages = json.loads(subprocess.check_output(command))["packages"]
# Without those that are only for building and testing.
command = ["cargo", "tree", "--locked", "--target", target, "-e", "normal", "--prefix", "none"]
lines = subprocess.check_output(command, text=True, encoding="utf-8").splitlines()
used = {tuple(line.split()[:2]) for line in lines if line}
texts = collections.defaultdict(list)
for package in packages:
    if not package["source"] or (package["name"], "v" + package["version"]) not in used:
        continue
    name = f"{package['name']} {package['version']} ({package['license']})"
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in folder.iterdir() if f.is_file()]
    files += folder.glob("vendor/*/COPYING")  # the C library that comes with it
    files = [f for f in files if f.name.upper().startswith(("LICEN", "COPYING", "NOTICE"))]
    for text in {f.read_text("utf-8", "replace").strip() for f in files} or {f"See {package['repository'] or 'https://crates.io/crates/' + package['name']}"}:
        texts[text].append(name)
if "linux" in target:
    # The C library inside the command.
    copyright = "Copyright © 2005-2020 Rich Felker, et al."
    mit = next(text for text in texts if text.startswith("Permission is hereby granted"))
    texts[f"{copyright}\n\n{mit}"].append("musl (MIT)")
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("OpenNiimbot contains these libraries.")
for text, names in sorted(texts.items(), key=lambda item: item[1]):
    print(f"\n{'=' * 78}\n" + "\n".join(sorted(names)) + f"\n{'=' * 78}\n\n{text}")
