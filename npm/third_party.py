"""Write THIRD-PARTY-LICENSES.txt for the dng binary: every crate linked into it (normal deps of
package `dng` for the given target), with its license expression and the license/notice files
the crate ships. Usage: python third_party.py <out_file> [target]  (run from anywhere; uses ../Cargo.toml;
target defaults to x86_64-pc-windows-gnu, use x86_64-unknown-linux-musl for dng-linux-x64)."""
import json, os, re, subprocess, sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
TARGET = sys.argv[2] if len(sys.argv) > 2 else "x86_64-pc-windows-gnu"
EXE = "dng.exe" if "windows" in TARGET else "dng"
_BSD_HEAD = """Redistribution and use in source and binary forms, with or without modification, are permitted
provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and
   the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions
   and the following disclaimer in the documentation and/or other materials provided with the
   distribution.
"""
_BSD_TAIL = """
THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED
WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR
TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF
ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""
# Standard SPDX texts; the copyright line is printed in each crate's section (from its `authors`).
BSD = {
    "BSD-2-Clause": "BSD 2-Clause License\n\n" + _BSD_HEAD + _BSD_TAIL,
    "BSD-3-Clause": "BSD 3-Clause License\n\n" + _BSD_HEAD + """
3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse
   or promote products derived from this software without specific prior written permission.
""" + _BSD_TAIL,
}
LICENSE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)([-_.].*)?$", re.I)


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout


meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
by_key = {(p["name"], p["version"]): p for p in meta["packages"]}
workspace = {p["name"] for p in meta["packages"] if p["id"] in meta["workspace_members"]}

linked = set()
for line in cargo("tree", "-p", "dng", "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}").splitlines():
    m = re.match(r"^(\S+) v(\S+)", line.strip())
    if m and m.group(1) not in workspace:
        linked.add((m.group(1), m.group(2)))

crates = sorted((by_key[k] for k in linked), key=lambda p: (p["name"].lower(), p["version"]))
missing = []
out = [f"Third-party software in {EXE}", "=" * (23 + len(EXE)), "",
       f"{EXE} statically links the following {len(crates)} Rust crates. Each is listed with its declared",
       "license and the license/notice files it ships. dng itself is MIT licensed (see LICENSE).",
       "Where a crate is offered under a choice of licenses (e.g. \"MIT OR Apache-2.0\",",
       "\"Apache-2.0 OR GPL-2.0-only\"), dng uses it under the MIT or Apache-2.0 option.", ""]
for p in crates:
    out.append(f"  {p['name']} {p['version']}  ({p.get('license') or 'see license file'})")
out.append("")


for p in crates:
    d = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(d) if LICENSE_FILE.match(f) and os.path.isfile(os.path.join(d, f)))
    if p.get("license_file") and os.path.basename(p["license_file"]) not in files:
        files.append(p["license_file"])
    out += ["", "-" * 78, f"{p['name']} {p['version']}", f"License: {p.get('license') or 'see below'}"]
    if p.get("repository"):
        out.append(f"Repository: {p['repository']}")
    if not files:
        missing.append(p)
        out.append("(no license file shipped in the crate; terms are those of the license above, full text in the appendix)")
        if p.get("authors"):
            out.append("Copyright (c) " + ", ".join(p["authors"]))
    for f in files:
        with open(os.path.join(d, f), encoding="utf-8", errors="replace") as fh:
            out += ["", f"--- {f} ---", fh.read().rstrip()]

# Full texts for crates that ship none: take the canonical text from a crate that does ship it.
needed = set()
for p in missing:
    needed |= set(re.findall(r"[A-Za-z0-9.\-]+", p.get("license") or "")) - {"OR", "AND", "WITH"}
appendix = {"MIT": "LICENSE-MIT", "Apache-2.0": "LICENSE-APACHE", "LLVM-exception": "LICENSE"}
for spdx in sorted(needed):
    src = appendix.get(spdx)
    text = None
    # The LLVM exception text ships only in the LICENSE of the cranelift crates (Apache-2.0 + the exception).
    only = "cranelift-codegen" if spdx == "LLVM-exception" else None
    for p in [p for p in crates if only in (None, p["name"])] if src else []:
        path = os.path.join(os.path.dirname(p["manifest_path"]), src)
        if os.path.isfile(path):
            text = open(path, encoding="utf-8", errors="replace").read().rstrip()
            break
    if text is None and spdx in BSD:
        text = BSD[spdx]
    if text is None:
        sys.exit(f"no full text for {spdx}: add it to the appendix table")
    out += ["", "=" * 78, f"Appendix: {spdx}", text]

with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as fh:
    fh.write("\n".join(out) + "\n")
print(f"{len(crates)} crates, {len(missing)} without a shipped license file, appendix: {sorted(needed)}")
