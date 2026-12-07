#!/usr/bin/env python3
"""Exercise the documented artifact consumer in a genuinely separate fixture."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

DOC = Path(__file__).resolve().parent.parent / "docs" / "patch-verifier-ci.md"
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


def consumer_recipe():
    doc = DOC.read_text(encoding="utf-8")
    return doc.split("<!-- patch-verifier-consumer -->\n```bash\n", 1)[1].split(
        "\n```\n<!-- /patch-verifier-consumer -->", 1
    )[0]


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


def main():
    with tempfile.TemporaryDirectory(prefix="vet artifact smoke ") as directory:
        temp = Path(directory)
        launcher = temp / "consumer.sh"
        launcher.write_text(consumer_recipe(), encoding="utf-8")
        tools = temp / "no cargo path"
        tools.mkdir()
        for name in ("curl", "unzip", "uname", "mktemp", "sha256sum", "chmod", "rm"):
            path = shutil.which(name)
            assert path, f"missing documented consumer command: {name}"
            (tools / name).symlink_to(path)
        bash = shutil.which("bash")
        assert bash
        env = {"PATH": str(tools), "HOME": str(temp)}
        for key in ("VUE_VET_ARTIFACT_ID", "VUE_VET_ZIP_SHA256", "VUE_VET_REVISION",
                    "VUE_VET_ACTIONS_TOKEN"):
            env[key] = os.environ[key]

        def run(base, head, expected, error=None, overrides=None):
            result = subprocess.run(
                [bash, str(launcher), str(base), str(head)],
                env={**env, **(overrides or {})}, cwd=temp,
                text=True, capture_output=True, timeout=30,
            )
            assert result.returncode == expected, (result.returncode, result.stdout, result.stderr)
            if error:
                assert error in result.stderr and not result.stdout, result
                return None
            assert not result.stderr, result.stderr
            return json.loads(result.stdout)

        live = fixture(temp, "head with spaces", INLINE)
        git(live, "init")
        git(live, "add", "App.vue")
        git(live, "commit", "-m", "inline computed")
        base = temp / "detached base tree"
        git(live, "worktree", "add", "--detach", str(base), "HEAD")
        (live / "App.vue").write_text(EXTRACTED, encoding="utf-8")
        (live / "metrics.ts").write_text(HELPER, encoding="utf-8")
        assert "?? metrics.ts" in git(live, "status", "--porcelain")
        unchanged = run(base, live, 0)
        assert unchanged["status"] == "unchanged_within_model" and unchanged["model_complete"]
        assert unchanged["scopes"][0]["after_source"]["module_id"] == "metrics.ts"

        changed = fixture(temp, "hoisted", HOISTED)
        (changed / "metrics.ts").write_text(HELPER, encoding="utf-8")
        report = run(live, changed, 1)
        assert report["status"] == "changed"
        row = report["scopes"][0]
        assert row["before_source"]["module_id"] == "metrics.ts"
        assert row["after_source"]["module_id"] == "App.vue"
        evidence = row["changes"][0]
        assert evidence["change"] == "tracking_evidence_removed"
        assert evidence["property"] == "frameP95" and evidence["before"][0]["span"]["length"] > 0

        unknown = fixture(temp, "dynamic", OPAQUE)
        assert run(base, unknown, 2)["status"] == "unknown"
        run(base, live, 3, "ZIP SHA-256 mismatch", {"VUE_VET_ZIP_SHA256": "0" * 64})
        run(base, live, 3, "build revision mismatch", {"VUE_VET_REVISION": "0" * 40})
    print("documented artifact consumer: exits 0/1/2, worktree, bad hash and wrong revision OK")


if __name__ == "__main__":
    main()
