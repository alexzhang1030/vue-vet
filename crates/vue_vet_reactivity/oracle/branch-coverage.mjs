// Runtime oracle only. Vue Vet's analysis does not load this module or execute the app.
import assert from "node:assert/strict";
import { computed, effectScope, reactive, ref, version, watchSyncEffect } from "vue";

assert.equal(version, "3.5.40");

for (const [outerValue, innerValue, expected] of [
  [false, false, false],
  [false, true, true],
  [true, false, true],
  [true, true, true],
]) {
  const outer = ref(outerValue);
  const inner = ref(innerValue);
  const metric = ref(1);
  const tracked = new Set();
  const label = computed(() => outer.value ? metric.value : inner.value ? metric.value : 0, {
    onTrack: ({ target }) => tracked.add(target),
  });
  assert.equal(label.value, expected ? 1 : 0);
  assert.equal(tracked.has(metric), expected, `metric: outer=${outerValue}, inner=${innerValue}`);
}

// Reduced Heatmap badge: the tracked read differs even when the rendered
// value would not. Crossing the threshold must still react in both versions.
for (const hoisted of [true, false]) {
  const scope = effectScope();
  const stats = reactive({ samples: 119, frameP95: 20 });
  let runs = 0;
  let visible;
  try {
    scope.run(() => {
      const badge = computed(() => {
        runs += 1;
        if (hoisted) {
          const frame = stats.frameP95;
          if (stats.samples < 120) return "Measuring";
          return frame > 24 ? "Over budget" : "Smooth";
        }
        if (stats.samples < 120) return "Measuring";
        return stats.frameP95 > 24 ? "Over budget" : "Smooth";
      });
      watchSyncEffect(() => { visible = badge.value; });
    });

    assert.equal(visible, "Measuring");
    stats.frameP95 = 30;
    assert.equal(visible, "Measuring");
    assert.equal(runs, hoisted ? 2 : 1);
    stats.samples = 120;
    assert.equal(visible, "Over budget");
    stats.frameP95 = 16;
    assert.equal(visible, "Smooth");
    assert.equal(runs, hoisted ? 4 : 3);
  } finally {
    scope.stop();
  }
}

console.log("branch coverage: four paths and both Heatmap variants match Vue 3.5.40");
