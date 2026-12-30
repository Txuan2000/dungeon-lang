#!/usr/bin/env python3
import json
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

import ci_scope
from ci_scope import ALL, FILLS_CACHE

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github" / "workflows"


def conditions(workflow: str) -> dict[str, str]:
    text = (WORKFLOWS / workflow).read_text(encoding="utf-8").split("\njobs:\n")[1]
    blocks = re.split(r"^  ([a-z0-9-]+):$", text, flags=re.M)[1:]
    return {name: "".join(re.findall(r"^    if: (.*)$", body, re.M)) for name, body in zip(blocks[::2], blocks[1::2])}


class Workflows(unittest.TestCase):
    def test_every_job_asks_whether_to_run(self):
        ci = conditions("ci.yml")
        for name in ci_scope.SINGLE:
            self.assertEqual(ci.pop(name), f"contains(fromJSON(needs.scope.outputs.jobs), '{name}')")
        for name, key in {"test-linux": "linux", "test-windows": "windows", "browsers": "browsers",
                          "c-compilers": "c-compilers"}.items():
            self.assertEqual(ci.pop(name), f"needs.scope.outputs.{key} != '[]'")
        self.assertEqual(set(ci), {"scope", "repro-compare"})
        self.assertEqual(conditions("platforms.yml"), {"scope": "", "native": "needs.scope.outputs.native != '[]'"})


class OnMain(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(self.dir.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.dir.name)
        self.git("init", "-q", "-b", "main")
        self.commit("a")

    def git(self, *args):
        me = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", *me, *args], check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, name):
        Path(name).write_text(name, encoding="utf-8")
        self.git("add", name)
        self.git("commit", "-qm", name)
        return self.git("rev-parse", "HEAD")

    def merge(self, branch):
        before = self.git("rev-parse", "main")
        self.git("switch", "-q", "main")
        self.git("merge", "-q", "--no-ff", "-m", "merge", branch)
        return before

    def test_a_merge_of_an_up_to_date_branch_was_tested(self):
        self.git("switch", "-qc", "topic")
        head = self.commit("b")
        before = self.merge("topic")
        self.assertEqual(ci_scope.tested_head(before), head)
        self.assertEqual(ci_scope.changed(before, "HEAD"), ["b"])

    def test_a_merge_of_an_old_branch_was_not(self):
        self.git("switch", "-qc", "topic")
        self.commit("b")
        self.git("switch", "-q", "main")
        self.commit("c")
        self.assertIsNone(ci_scope.tested_head(self.merge("topic")))

    def test_the_same_files_on_an_old_branch_were_not(self):
        self.git("switch", "-qc", "topic")
        self.commit("b")
        self.commit("c")
        self.git("switch", "-q", "main")
        self.commit("c")
        self.assertIsNone(ci_scope.tested_head(self.merge("topic")))

    def test_a_direct_push_or_two_merges_at_once_were_not(self):
        start = self.git("rev-parse", "main")
        self.commit("c")
        self.assertIsNone(ci_scope.tested_head(start))
        self.git("switch", "-qc", "topic")
        self.commit("b")
        self.merge("topic")
        self.assertIsNone(ci_scope.tested_head(start))

    def test_a_pull_request_runs_what_its_files_need(self):
        self.git("switch", "-qc", "topic")
        self.commit("b.md")
        self.merge("topic")
        self.assertEqual(ci_scope.decide("pull_request", ""), {"docs"})

    def test_an_unreachable_api_runs_every_job(self):
        self.git("switch", "-qc", "topic")
        self.commit("b")
        os.environ.pop("GITHUB_API_URL", None)
        self.assertEqual(ci_scope.decide("push", self.merge("topic")), ALL)


class Jobs(unittest.TestCase):
    def reply(self, path):
        if path.startswith("actions/runs?"):
            ci, platforms = ".github/workflows/ci.yml", ".github/workflows/platforms.yml"
            return {"workflow_runs": [{"id": 1, "run_number": 1, "path": ci}, {"id": 2, "run_number": 2, "path": ci},
                                      {"id": 3, "run_number": 9, "path": platforms},
                                      {"id": 4, "run_number": 9, "path": ".github/workflows/other.yml"}]}
        return {"jobs": {
            "1": [{"name": "lint", "conclusion": "success"}, {"name": "cross", "conclusion": "success"}],
            "2": [{"name": "lint", "conclusion": "success"}, {"name": "cross", "conclusion": "failure"},
                  {"name": "fuzz", "conclusion": None}, {"name": "proofs", "conclusion": "skipped"}],
            "3": [{"name": "macos-x64 (dg)", "conclusion": "success"},
                  {"name": "macos-arm64 (dg)", "conclusion": "cancelled"}],
            "4": [{"name": "audit", "conclusion": "success"}],
        }[path.split("/")[2]]}

    def test_only_a_success_in_the_latest_run_counts(self):
        self.assertEqual(ci_scope.passed("abc", self.reply), {"lint", "macos-x64 (dg)"})

    def test_a_green_pull_request_leaves_nothing_for_main(self):
        self.assertEqual(ci_scope.left_on_main(["README.md"], set(ALL)), set())
        self.assertEqual(ci_scope.left_on_main(["crates/dg-ir/src/lib.rs"], set(ALL) - {"macos-x64 (dg)"}),
                         {"macos-x64 (dg)"})

    def test_new_dependencies_are_compiled_on_main_to_fill_its_cache(self):
        self.assertEqual(ci_scope.left_on_main(["Cargo.lock"], set(ALL)), set(FILLS_CACHE))
        self.assertEqual(len(FILLS_CACHE), 6)

    def test_weekly_and_manual_runs_are_complete(self):
        for event in ("schedule", "workflow_dispatch"):
            self.assertEqual(ci_scope.decide(event, ""), ALL)

    def test_the_two_reproducibility_jobs_go_together(self):
        self.assertEqual(ci_scope.outputs({"repro-windows"})["jobs"], ["repro-linux", "repro-windows"])

    def test_matrices_name_the_jobs_that_run(self):
        out = ci_scope.outputs({"test-linux (dg)", "browsers (Safari)", "macos-x64 (run-all)"})
        self.assertEqual(out["linux"], ["dg"])
        self.assertEqual(out["windows"], [])
        self.assertEqual(out["c-compilers"], [])
        self.assertEqual(out["browsers"], [{"name": "Safari", "runner": "macos-latest"}])
        self.assertEqual(out["native"], [{"name": "macos-x64", "runner": "macos-15-intel", "part": "run-all"}])
        self.assertNotIn("\n", json.dumps(out))


class Local(unittest.TestCase):
    def test_every_quick_stage_is_tied_to_a_job(self):
        text = (ROOT / "scripts" / "verify_all.sh").read_text(encoding="utf-8")
        quick = set(re.findall(r"^add (\S+) +host +1 ", text, re.M))
        self.assertEqual(set(ci_scope.STAGES), quick - {"build", "ci-setup"})
        self.assertLessEqual(set(ci_scope.STAGES.values()), ALL)


class Files(unittest.TestCase):
    def jobs(self, *files):
        return ci_scope.jobs_for(list(files))

    def test_the_core_and_anything_unknown_run_every_job(self):
        for f in ("crates/dg-cgen/runtime/dg_rt.h", "crates/dg-cgen/src/lib.rs", "crates/dg-ir/src/lib.rs",
                  "crates/dg-opt/src/lib.rs", "crates/dg-parse/src/parser.rs", "crates/dg-ast/src/lib.rs",
                  "crates/dg-front/src/resolve.rs", "crates/dg-front/std/prelude.dg", "crates/dg/src/main.rs",
                  "crates/dg/src/toolchain.rs", "Cargo.lock", "Cargo.toml",
                  ".github/workflows/ci.yml", ".github/actions/setup/action.yml", "scripts/ci_scope.py",
                  "scripts/ci_test.sh", "tests/run_all.sh", "tests/ffi/07_sqlite/src/main.dg", ".gitattributes",
                  "examples/web_todo/src/main.dg", "a/new/place.xyz"):
            self.assertEqual(self.jobs(f), ALL, f)
        self.assertEqual(self.jobs("README.md", "crates/dg-cgen/runtime/dg_rt.h"), ALL)

    def test_documents_run_only_the_document_job(self):
        self.assertEqual(self.jobs("README.md", "docs/audit/X.md", "docs/dungeon-ai-harness/spec/grammar.ebnf",
                                   "npm/dg/README.md", "examples/web_todo/README.md", "docs/roadmap/plan.md"), {"docs"})

    def test_workflows_outside_ci_run_no_test_job(self):
        for file in ("bench/http/run.sh", "scripts/check_npm_install.sh", ".github/workflows/http-bench.yml", ".github/workflows/npm-install.yml",
                     ".github/workflows/vscode.yml"):
            self.assertEqual(self.jobs(file), ci_scope.CHECKED, file)

    def test_every_source_file_is_linted(self):
        tracked = subprocess.run(["git", "ls-files", "crates", "scripts", "tests", "Cargo.lock"], cwd=ROOT, check=True,
                                 capture_output=True, text=True, encoding="utf-8").stdout.splitlines()
        self.assertGreater(len(tracked), 1000)
        for f in tracked:
            self.assertLessEqual({"lint", "docs"}, self.jobs(f), f)

    def test_each_rule_names_real_jobs_and_matches_a_file(self):
        tracked = subprocess.run(["git", "ls-files"], cwd=ROOT, check=True, capture_output=True, text=True,
                                 encoding="utf-8").stdout.splitlines()
        first = {next((i for i, (p, _) in enumerate(ci_scope.RULES) if p.search(f)), None) for f in tracked}
        for i, (pattern, jobs) in enumerate(ci_scope.RULES):
            self.assertIn(i, first, pattern.pattern)
            self.assertLessEqual(set(jobs), ALL, pattern.pattern)

    def test_a_change_runs_the_tests_that_read_it(self):
        both = {"macos-x64 (dg)", "windows-arm64 (dg)"}
        for f, needed in {
            "crates/dg-front/std/yaml.dg": both | {"sanitize", "macos-arm64 (run-all)", "linux-arm64 (run-all)"},
            "crates/dg-front/std/webrtc.dg": both | {"sanitize", "sanitize-tls", "browsers (Safari)"},
            "crates/dg/src/lsp/nav.rs": both | {"test-linux (crates)"},
            "crates/dg/tests/clif_diff.rs": {"macos-arm64 (compilers)", "test-linux (compilers)"},
            "crates/dg/tests/rust_deps.rs": {"python", "windows-arm64 (dg)"},
            "crates/dg/tests/fixtures/rust_direct/kit/src/lib.rs": {"python", "windows-arm64 (dg)"},
            "crates/dg/src/rust_crate.rs": {"python", "windows-arm64 (dg)"},
            "crates/dg-llvm/src/lib.rs": both | {"backends", "cross", "repro-linux", "scratch", "macos-x64 (compilers)"},
            "crates/dg-jsgen/src/lib.rs": {"backends", "macos-x64 (run-all)"},
            "crates/dg-cbind/src/lib.rs": both | {"sanitize", "test-windows (compilers)"},
            "crates/dg-cbind/src/cpp/emit.rs": {"run-all-linux", "test-windows (run-all)", "test-linux (crates)"},
            "tests/ffi/13_import_cpp/cpp/shapes.hpp": {"run-all-linux", "test-windows (run-all)"},
            "crates/dg-verify/src/lib.rs": {"proofs", "macos-x64 (crates)", "run-all-linux"},
            "scripts/check_two_compilers.py": {"c-compilers (Linux)", "c-compilers (Windows)"},
            "scripts/skips.sh": {"cross", "python", "sanitize-tls", "macos-x64 (dg)"},
            "tests/run/01_arithmetic.dg": {"sanitize", "c-compilers (Windows)", "windows-arm64 (run-all)", "test-linux (compilers)"},
            "tests/browser/src/page.html": {"browsers (Safari)"},
        }.items():
            self.assertLessEqual(needed, self.jobs(f), f)

    def test_programs_checked_over_tls_or_in_a_browser_use_no_offline_module(self):
        std = ROOT / "crates" / "dg-front" / "std"

        def imports(path):
            return set(re.findall(r"^import std\.(\w+)", path.read_text(encoding="utf-8"), re.M))

        script = (ROOT / "scripts" / "check_asan_tls.sh").read_text(encoding="utf-8")
        programs = [ROOT / p for p in re.findall(r"tests/ffi/\w+/src", script)] + [ROOT / "tests" / "browser" / "src"]
        self.assertGreater(len(programs), 3)
        used = {"http", "ws", "net", "fetch"}
        for f in (f for d in programs for f in d.glob("*.dg")):
            used |= imports(f)
        while (more := {m for u in used for m in imports(std / f"{u}.dg")} - used):
            used |= more
        self.assertEqual(used & set(ci_scope.OFFLINE_STD.split("|")), set())


if __name__ == "__main__":
    unittest.main()
