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


LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
LONG = {
    "letter": "l", "uppercaseletter": "lu", "lowercaseletter": "ll", "titlecaseletter": "lt",
    "casedletter": "lc", "modifierletter": "lm", "otherletter": "lo", "mark": "m",
    "nonspacingmark": "mn", "spacingmark": "mc", "enclosingmark": "me", "number": "n",
    "decimalnumber": "nd", "letternumber": "nl", "othernumber": "no", "punctuation": "p",
    "connectorpunctuation": "pc", "dashpunctuation": "pd", "openpunctuation": "ps",
    "closepunctuation": "pe", "initialpunctuation": "pi", "finalpunctuation": "pf",
    "otherpunctuation": "po", "symbol": "s", "mathsymbol": "sm", "currencysymbol": "sc",
    "modifiersymbol": "sk", "othersymbol": "so", "separator": "z", "spaceseparator": "zs",
    "lineseparator": "zl", "paragraphseparator": "zp", "other": "c", "control": "cc",
    "format": "cf", "privateuse": "co", "unassigned": "cn",
}


def merged(ranges):
    out = []
    for lo, hi in sorted(ranges):
        if out and out[-1][1] + 1 == lo:
            out[-1][1] = hi
        else:
            out.append([lo, hi])
    return out


def categories():
    out, first = {}, None
    for line in (ucd / "UnicodeData.txt").read_text("utf-8").splitlines():
        f = line.split(";")
        c = int(f[0], 16)
        if f[1].endswith(", First>"):
            first = c
            continue
        out.setdefault(f[2].lower(), []).append((first if first is not None else c, c))
        first = None
    del out["cs"]
    return {k: merged(v) for k, v in out.items()}


def scripts():
    out = {}
    for line in (ucd / "Scripts.txt").read_text("utf-8").splitlines():
        m = re.match(r"([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*(\w+)", line)
        if m:
            out.setdefault(m[3].replace("_", "").lower(), []).append((int(m[1], 16), int(m[2] or m[1], 16)))
    return {k: merged(v) for k, v in out.items()}


def packed(ranges):
    out, at = "", 0
    for lo, hi in ranges:
        for n in (lo - at, hi - lo):
            while n > 31:
                out += LETTERS[32 + (n & 31)]
                n >>= 5
            out += LETTERS[n]
        at = hi + 1
    return out


def cases_of(rows, indent="            "):
    return "".join(f'{indent}"{k} {v}",\n' for k, v in sorted(rows.items()))


module = root / "crates/dg-front/std/unicode.dg"
text, n = re.subn(
    r"(?<=^# scripts/gen_unicode.py\n).*",
    lambda _: "## @internal\nfn short_name(name: str) -> str:\n    let found = entry(\n        [\n"
    + cases_of(LONG)
    + "        ],\n        name,\n    )\n    return name if found == \"\" else found\n\n## @internal\nfn table(name: str) -> str:\n    return entry(\n        [\n"
    + cases_of({k: packed(v) for k, v in (categories() | scripts()).items()})
    + '        ],\n        name,\n    )\n',
    module.read_text("utf-8"),
    flags=re.S | re.M,
)
assert n == 1, module
module.write_text(text, "utf-8", newline="\n")
