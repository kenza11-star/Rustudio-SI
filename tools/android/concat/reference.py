#!/usr/bin/env python3
"""Writes src/mcp/concat_api.txt, what the motion_help tool serves, from a Concat
checkout at the commit in COMMIT. Usage: reference.py CONCAT_DIR

Concat is AGPL-3.0-or-later, (c) Jareer Abdullah; the text is its own source.
"""
import re
import sys
from pathlib import Path

src = Path(sys.argv[1]) / "src/crates/concat-api/src"
here = Path(__file__).resolve().parent


def code(line):
    return re.sub(r'"(\\.|[^"\\])*"', '""', line.split("//")[0])


def block(lines, i):
    """The item starting at lines[i], up to where its braces or itself close."""
    depth, opened = 0, False
    for j in range(i, len(lines)):
        c = code(lines[j])
        depth += c.count("{") - c.count("}")
        opened = opened or "{" in c
        if depth <= 0 and (opened or c.rstrip().endswith((",", ";"))):
            return j + 1
    return len(lines)


def clean(lines):
    out = []
    for line in lines:
        s = line.strip()
        if s.startswith("#[") and "serde" not in s:
            continue
        out.append(s.replace("///", "//"))
    return "\n".join(out)


methods, types = [], []
for name in ["message.rs", "wire.rs"]:
    lines = (src / name).read_text().split("#[cfg(test)]\nmod ")[0].splitlines()
    for i, line in enumerate(lines):
        m = re.match(r"pub (?:enum|struct) (\w+)", line)
        if not m:
            continue
        start = i
        while start and lines[start - 1].startswith(("///", "#[")):
            start -= 1
        body = lines[start : block(lines, i)]
        if m.group(1) != "Request":
            types.append((m.group(1), clean(body)))
            continue
        # One entry a method: its comment, then its fields.
        j, end, pending = i - start + 1, len(body) - 1, []
        while j < end:
            s = body[j].strip()
            if s.startswith(("///", "#[")) or not s:
                pending.append(body[j])
                j += 1
                continue
            stop = j + block(body[j:end], 0)
            rename = re.search(r'rename = "([^"]+)"', "\n".join(pending))
            if rename:
                methods.append((rename.group(1), clean(pending + body[j:stop])))
            pending, j = [], stop

out = here.parents[2] / "src/mcp/concat_api.txt"
out.write_text("".join(f"@@ {n}\n{t}\n" for n, t in methods + types))
print(len(methods), "methods,", len(types), "types")
