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
        for name, key in {"test-linux": "linux", "test-windows": "windows", "browsers": "browsers"}.items():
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

    def test_new_dependencies_are_compiled_on_main_to_fill_its_cache(self):
        self.assertEqual(ci_scope.left_on_main(["Cargo.lock"], set(ALL)), set(FILLS_CACHE))
        self.assertEqual(len(FILLS_CACHE), 6)

    def test_everything_but_a_push_runs_every_job(self):
        for event in ("pull_request", "schedule", "workflow_dispatch"):
            self.assertEqual(ci_scope.decide(event, ""), ALL)

    def test_the_two_reproducibility_jobs_go_together(self):
        self.assertEqual(ci_scope.outputs({"repro-windows"})["jobs"], ["repro-linux", "repro-windows"])

    def test_matrices_name_the_jobs_that_run(self):
        out = ci_scope.outputs({"test-linux (dg)", "browsers (Safari)", "macos-x64 (run-all)"})
        self.assertEqual(out["linux"], ["dg"])
        self.assertEqual(out["windows"], [])
        self.assertEqual(out["browsers"], [{"name": "Safari", "runner": "macos-latest"}])
        self.assertEqual(out["native"], [{"name": "macos-x64", "runner": "macos-15-intel", "part": "run-all"}])
        self.assertNotIn("\n", json.dumps(out))


if __name__ == "__main__":
    unittest.main()
