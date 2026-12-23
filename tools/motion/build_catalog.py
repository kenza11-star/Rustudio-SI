#!/usr/bin/env python3
"""Builds assets/motion/effects.json for Motion X from AbsentMotion's effect definitions.

Usage: python3 tools/motion/build_catalog.py /path/to/AbsentMotion/shared/assets/effects

Only the data an editor needs is kept (id, name, category, description, aliases and the
parameters with their types, defaults, ranges and options). The shader source (sksl) and
the native flags belong to AbsentMotion's rendering engine and are left out.
AbsentMotion is Apache-2.0 (see docs/MOTIONX.md).
"""
import glob, json, os, sys

src = sys.argv[1]
order = json.load(open(os.path.join(src, "index.json")))
rank = {eid: i for i, eid in enumerate(order)}
out = []
for path in sorted(glob.glob(os.path.join(src, "*.json"))):
    if os.path.basename(path) == "index.json":
        continue
    try:
        d = json.load(open(path))
    except Exception:
        continue
    if not isinstance(d, dict) or "id" not in d or not isinstance(d.get("params"), list):
        continue
    params = []
    for p in d["params"]:
        q = {"id": p["id"], "label": p.get("label", p["id"]), "type": p["type"], "default": p.get("default")}
        for k in ("min", "max", "step", "options", "unit", "section"):
            if k in p:
                q[k] = p[k]
        if p.get("hidden"):
            q["hidden"] = True
        params.append(q)
    e = {"id": d["id"], "name": d.get("name", d["id"]), "category": d.get("category") or "other",
         "description": d.get("description", ""), "params": params}
    if d.get("aliases"):
        e["aliases"] = d["aliases"]
    out.append(e)
out.sort(key=lambda e: (rank.get(e["id"], 10**6), e["id"]))
os.makedirs("assets/motion", exist_ok=True)
with open("assets/motion/effects.json", "w") as f:
    json.dump({"source": "AbsentMotion (Apache-2.0) shared/assets/effects", "effects": out}, f, separators=(",", ":"), ensure_ascii=False)
print(len(out), "effects,", sum(len(e["params"]) for e in out), "parameters")
