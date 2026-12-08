#!/usr/bin/env python3
"""Exercise the documented artifact consumer in a genuinely separate fixture."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import sys

ACTION = Path(__file__).resolve().parent.parent / ".github" / "actions" / "verify-reactivity-patch"
INLINE = """<script setup>
import { computed, reactive } from 'vue'
const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })
const label = computed(() => {
  const status = stats.status
  const samples = stats.samples
  if (status === 'ready' && samples >= 120) return stats.frameP95
  return 0
})
</script>
<template><span>{{ label }}</span></template>
"""
EXTRACTED = """<script setup>
import { computed, reactive } from 'vue'
import { readFrame as getFrame } from './metrics'
const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })
const label = computed(() => getFrame(stats))
</script>
<template><span>{{ label }}</span></template>
"""
HELPER = """export function readFrame(input) {
  const status = input.status
  const samples = input.samples
  if (status === 'ready' && samples >= 120) return input.frameP95
  return 0
}
"""
HOISTED = INLINE.replace(
    "const label =", "const frame = stats.frameP95\nconst label ="
).replace("return stats.frameP95", "return frame")
OPAQUE = INLINE.replace(
    "return stats.frameP95", "return lookup(stats)"
)


def git(root, *args):
    return subprocess.run(
        ["git", "-C", str(root), "-c", "user.name=Fixture", "-c",
         "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", *args],
        check=True, text=True, capture_output=True,
    ).stdout


def fixture(root, name, source):
    project = root / name
    project.mkdir()
    (project / "App.vue").write_text(source, encoding="utf-8")
    return project


def prepare_cases(temp):
    live = fixture(temp, "head with spaces", INLINE)
    git(live, "init")
    git(live, "add", "App.vue")
    git(live, "commit", "-m", "inline computed")
    base = temp / "detached base tree"
    git(live, "worktree", "add", "--detach", str(base), "HEAD")
    (live / "App.vue").write_text(EXTRACTED, encoding="utf-8")
    (live / "metrics.ts").write_text(HELPER, encoding="utf-8")
    assert "?? metrics.ts" in git(live, "status", "--porcelain")
    changed = fixture(temp, "hoisted", HOISTED)
    (changed / "metrics.ts").write_text(HELPER, encoding="utf-8")
    return {
        "base": base, "live": live, "changed": changed,
        "unknown": fixture(temp, "dynamic", OPAQUE),
    }


def check_verdict(results, expected):
    if expected == "unchanged_within_model":
        assert results["model_complete"]
        assert results["scopes"][0]["after_source"]["module_id"] == "metrics.ts"
    if expected == "changed":
        row = results["scopes"][0]
        assert row["before_source"]["module_id"] == "metrics.ts"
        assert row["after_source"]["module_id"] == "App.vue"
        evidence = row["changes"][0]
        assert evidence["change"] == "tracking_evidence_removed"
        assert evidence["property"] == "frameP95" and evidence["before"][0]["span"]["length"] > 0
    assert results["status"] == expected


def command_env(tools):
    tools.mkdir()
    for name in ("bash", "curl", "unzip", "uname", "mktemp", "sha256sum", "chmod", "rm", "jq"):
        path = shutil.which(name)
        assert path, f"missing documented consumer command: {name}"
        (tools / name).symlink_to(path)
    return {"PATH": str(tools), "HOME": str(tools.parent)}


def action_cases():
    folder = Path(tempfile.mkdtemp(prefix="vue-vet action cases ", dir=os.environ["RUNNER_TEMP"]))
    paths = prepare_cases(folder)
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        for key, path in paths.items():
            out.write(f"{key}={path}\n")


def main():
    with tempfile.TemporaryDirectory(prefix="vet artifact smoke ") as directory:
        temp = Path(directory)
        env = command_env(temp / "no cargo path")
        env["GITHUB_ACTION_PATH"] = str(ACTION)
        env["RUNNER_TEMP"] = str(temp)
        for key in ("VUE_VET_ARTIFACT_ID", "VUE_VET_ZIP_SHA256", "VUE_VET_REVISION",
                    "VUE_VET_ACTIONS_TOKEN"):
            env[key] = os.environ[key]
        cases = prepare_cases(temp)
        modes = {
            "live": (cases["base"], 0, "unchanged_within_model"),
            "changed": (cases["live"], 1, "changed"),
            "unknown": (cases["base"], 2, "unknown"),
        }

        def command(base, head, expected, error=None, overrides=None):
            result = subprocess.run(
                [str(temp / "no cargo path" / "bash"), str(ACTION / "consume.sh"),
                 str(base), str(head)],
                env={**env, **(overrides or {})}, cwd=temp,
                text=True, capture_output=True, timeout=30,
            )
            assert result.returncode == expected, (result.returncode, result.stdout, result.stderr)
            if error:
                assert error in result.stderr and not result.stdout, result
                return None
            assert not result.stderr, result.stderr
            return json.loads(result.stdout)

        def action(base, head, expected, verdict, error=None, overrides=None):
            outputs = temp / "action outputs.txt"
            outputs.write_text("", encoding="utf-8")
            result = subprocess.run(
                [str(temp / "no cargo path" / "bash"), str(ACTION / "action.sh")],
                env={**env, "GITHUB_OUTPUT": str(outputs), "VUE_VET_BASE": str(base),
                     "VUE_VET_HEAD": str(head), **(overrides or {})},
                cwd=temp, text=True, capture_output=True, timeout=30,
            )
            assert result.returncode == expected and not result.stdout, result
            data = dict(line.split("=", 1) for line in outputs.read_text().splitlines())
            assert data["exit-code"] == str(expected) and data["verdict"] == verdict, data
            if error:
                assert error in result.stderr and not data["report-path"], result
                return
            assert not result.stderr, result.stderr
            report = Path(data["report-path"])
            assert report.is_relative_to(temp) and report.stat().st_mode & 0o777 == 0o600
            check_verdict(json.loads(report.read_text(encoding="utf-8")), verdict)

        for name, (base, expected, verdict) in modes.items():
            check_verdict(command(base, cases[name], expected), verdict)
            action(base, cases[name], expected, verdict)
        for message, overrides in (
            ("ZIP SHA-256 mismatch", {"VUE_VET_ZIP_SHA256": "0" * 64}),
            ("build revision mismatch", {"VUE_VET_REVISION": "0" * 40}),
        ):
            action(cases["base"], cases["live"], 3, "error", message, overrides)
        # The local assertion uses an invalid credential to prove the fork
        # rejection is before transport and cannot be replaced by its error.
        event = temp / "fork.json"
        event.write_text('{"pull_request":{"head":{"repo":{"full_name":"fork/vue-vet"}}}}')
        action(cases["base"], cases["live"], 3, "error", "fork pull requests", {
            "GITHUB_EVENT_NAME": "pull_request", "GITHUB_EVENT_PATH": str(event),
            "GITHUB_REPOSITORY": "alexzhang1030/vue-vet", "VUE_VET_ACTIONS_TOKEN": "invalid",
        })
        action(cases["base"], cases["live"], 3, "error", "pull_request_target is not supported", {
            "GITHUB_EVENT_NAME": "pull_request_target", "VUE_VET_ACTIONS_TOKEN": "invalid",
        })
        action(cases["base"], temp / "missing head", 3, "error", "valid patch verdict")
    print("artifact consumer and action driver: exits 0/1/2, worktree, bad pins and fork rejection OK")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--prepare-action-cases":
        action_cases()
    else:
        main()
