#!/usr/bin/env python3 -I
"""Write THIRD-PARTY-NOTICES.txt: every dependency in Cargo.lock with its
license expression and the license/notice files shipped in its crate source.
Run from the repo root after `cargo fetch`: python3 -I tools/gen_notices.py"""
import json, os, subprocess, sys

# Only crates that can end up in a macOS build (both Mac architectures).
ids = set()
for triple in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
    m = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1",
         "--filter-platform", triple]))
    ids |= {n["id"] for n in m["resolve"]["nodes"]}
meta = m
root = {p["id"] for p in meta["packages"] if p["source"] is None}
pkgs = sorted((p for p in meta["packages"] if p["id"] in ids and p["id"] not in root),
              key=lambda p: (p["name"], p["version"]))
KEYS = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")
texts = {}      # license text -> [crate labels]
nolicense = []
for p in pkgs:
    d = os.path.dirname(p["manifest_path"])
    label = f"{p['name']} {p['version']} ({p['license'] or 'see files'})"
    if p.get("repository"):
        label += f" - {p['repository']}"
    found = False
    for f in sorted(os.listdir(d)):
        if f.upper().startswith(KEYS) and os.path.isfile(os.path.join(d, f)):
            found = True
            t = open(os.path.join(d, f), encoding="utf-8", errors="replace").read().strip()
            texts.setdefault(t, []).append(label)
    if not found:
        nolicense.append(label)
out = ["LanView includes the following third-party software.\n"]
if nolicense:
    out.append("The following crates ship no license file in their package; they are\n"
               "distributed under the license named in their Cargo.toml (shown), whose\n"
               "standard text applies:\n")
    out += ["  " + l for l in nolicense] + [""]
for t, labels in sorted(texts.items(), key=lambda kv: kv[1][0]):
    out.append("=" * 78)
    out += labels
    out.append("-" * 78)
    out.append(t)
    out.append("")
open("THIRD-PARTY-NOTICES.txt", "w").write("\n".join(out) + "\n")
print(len(pkgs), "crates;", len(texts), "distinct texts;", len(nolicense), "without a license file")
