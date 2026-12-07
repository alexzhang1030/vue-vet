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
