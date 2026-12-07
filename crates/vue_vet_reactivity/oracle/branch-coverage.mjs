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

// Runtime premise for the static comparison; no benchmark or scheduler claim.
for (const gateValue of [false, true]) {
  const gate = ref(gateValue);
  const metric = ref(1);
  for (const alternate of [false, true]) {
    const seen = new Set();
    const label = computed(
      alternate ? () => gate.value ? 0 : metric.value : () => gate.value ? metric.value : 0,
      { onTrack: ({ target }) => seen.add(target) },
    );
    void label.value;
    assert.equal(seen.has(metric), gateValue !== alternate);
  }
}
for (const [status, samples, before, after] of [
  ["ready", 119, false, false], ["ready", 180, true, false],
  ["ready", 240, true, true], ["measuring", 240, false, false],
]) {
  const stats = reactive({ status, samples, frameP95: 16 });
  for (const [get, expected] of [
    [() => stats.status === "ready" && stats.samples >= 120 ? stats.frameP95 : 0, before],
    [() => stats.status === "ready" && stats.samples >= 240 ? stats.frameP95 : 0, after],
    [() => (stats.status === "ready") && ((stats.samples) >= (120)) ? stats.frameP95 : 0, before],
  ]) {
    const keys = new Set();
    const label = computed(get, { onTrack: ({ key }) => keys.add(key) });
    void label.value;
    assert.equal(keys.has("frameP95"), expected);
  }
}
console.log("branch comparison: arm swap, formatting, and Heatmap threshold match Vue 3.5.40");
