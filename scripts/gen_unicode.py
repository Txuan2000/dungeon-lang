#!/usr/bin/env python3
import pathlib
import re
import sys

ucd = pathlib.Path(sys.argv[1])
root = pathlib.Path(__file__).resolve().parent.parent


def alphabetic():
    out = []
    for line in (ucd / "DerivedCoreProperties.txt").read_text("utf-8").splitlines():
        m = re.match(r"([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*Alphabetic\b", line)
        if m:
            lo = int(m[1], 16)
            hi = int(m[2] or m[1], 16)
            if out and out[-1][1] + 1 == lo:
                out[-1][1] = hi
            else:
                out.append([lo, hi])
    return out


def cases(column):
    out = []
    for line in (ucd / "UnicodeData.txt").read_text("utf-8").splitlines():
        f = line.split(";")
        if not f[column]:
            continue
        c, delta = int(f[0], 16), int(f[column], 16) - int(f[0], 16)
        if out and out[-1][3] == delta:
            lo, hi, step, _ = out[-1]
            if lo == hi and c - hi in (1, 2):
                out[-1] = [lo, c, c - hi, delta]
                continue
            if lo != hi and c - hi == step:
                out[-1][1] = c
                continue
        out.append([c, c, 1, delta])
    return out


tables = [("alpha", alphabetic()), ("upper", cases(12)), ("lower", cases(13))]


def body(rows, opening, closing):
    lines, line = [], "   "
    for row in rows:
        item = f" {opening}{', '.join(map(str, row))}{closing},"
        if len(line) + len(item) > 150:
            lines.append(line)
            line = "   "
        line += item
    return "\n".join(lines + [line])


def put(path, text):
    p = root / path
    s = p.read_text("utf-8")
    new, n = re.subn(
        r"(?<=/\* unicode tables: scripts/gen_unicode.py \*/\n).*?(?=/\* end of unicode tables \*/)",
        lambda _: text,
        s,
        flags=re.S,
    )
    assert n == 1, path
    p.write_text(new, "utf-8", newline="\n")


put(
    "crates/dg-cgen/runtime/dg_rt.h",
    "".join(
        f"static const int32_t dg_uc_{name}[][{len(rows[0])}] = {{\n{body(rows, '{', '}')}\n}};\n"
        for name, rows in tables
    ),
)
put(
    "crates/dg-jsgen/runtime/rt.js",
    "".join(
        f"const UC_{name.upper()} = [\n{body(rows, '[', ']')}\n];\n" for name, rows in tables
    ),
)
print({name: len(rows) for name, rows in tables})
