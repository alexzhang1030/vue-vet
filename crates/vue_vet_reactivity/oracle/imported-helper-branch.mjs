// Test-only runtime premise. Vue Vet neither imports nor runs these helpers.
import assert from "node:assert/strict";
import { computed, reactive, version } from "vue";
import { readArgumentAt120, readArgumentAt240, readAt120, readAt240, setStats } from "./cases/direct-import-reader.mjs";

assert.equal(version, "3.5.40");
for (const [status, samples, before, after] of [
  ["ready", 119, false, false],
  ["ready", 180, true, false],
  ["ready", 240, true, true],
  ["measuring", 240, false, false],
]) {
  for (const [getFrame, expected] of [[readAt120, before], [readAt240, after]]) {
    setStats(reactive({ status, samples, frameP95: 16 }));
    const tracked = new Set();
    const label = computed(() => getFrame(), { onTrack: ({ key }) => tracked.add(key) });
    assert.equal(label.value, expected ? 16 : 0);
    assert.equal(tracked.has("frameP95"), expected);
    const stats = reactive({ status, samples, frameP95: 16 });
    const readArgument = getFrame === readAt120 ? readArgumentAt120 : readArgumentAt240;
    const argumentReads = new Set();
    const argumentLabel = computed(() => readArgument(stats), {
      onTrack: ({ key }) => argumentReads.add(key),
    });
    assert.equal(argumentLabel.value, expected ? 16 : 0);
    assert(argumentReads.has("status") && argumentReads.has("samples"));
    assert.equal(argumentReads.has("frameP95"), expected);
  }
}
console.log("imported helper: threshold tracking matches Vue 3.5.40");


// Runtime-only premise for the CLI patch-verification integration fixture.
const frameStats = reactive({ status: "ready", samples: 180, frameP95: 16 });
const compareReads = (get) => {
  const keys = new Set();
  const scope = computed(get, { onTrack: ({ key }) => keys.add(key) });
  assert.equal(scope.value, 16);
  return [...keys].sort();
};
const inline = compareReads(() => {
  const status = frameStats.status;
  const samples = frameStats.samples;
  if (status === "ready" && samples >= 120) return frameStats.frameP95;
  return 0;
});
assert.deepEqual(compareReads(() => readArgumentAt120(frameStats)), inline);
const snapshot = frameStats.frameP95;
const hoisted = compareReads(() => {
  const status = frameStats.status;
  const samples = frameStats.samples;
  if (status === "ready" && samples >= 120) return snapshot;
  return 0;
});
assert.deepEqual(inline, ["frameP95", "samples", "status"]);
assert.deepEqual(hoisted, ["samples", "status"]);
console.log("patch verification: extraction preserves reads; hoisting drops the live tracked read");
