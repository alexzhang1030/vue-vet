// Internal runtime witness for the static exceptional-prefix classification.
import assert from "node:assert/strict";
import { computed, ref, version } from "vue";

assert.equal(version, "3.5.40");

const cases = [
  ["caught before read", (gate, metric) => {
    try { if (gate.value) throw 0; } catch {}
    return metric.value;
  }, true],
  ["rest of try", (gate, metric) => {
    try { if (gate.value) throw 0; return metric.value; } catch { return 0; }
  }, false],
  ["return in try", (gate, metric) => {
    try { if (gate.value) return 0; } catch {}
    return metric.value;
  }, false],
  ["escaping rethrow", (gate, metric) => {
    try { if (gate.value) throw 0; } catch { throw 1; }
    return metric.value;
  }, false, true],
  ["return in catch", (gate, metric) => {
    try { if (gate.value) throw 0; } catch { return 0; }
    return metric.value;
  }, false],
  ["rethrow caught by outer handler", (gate, metric) => {
    try { try { if (gate.value) throw 0; } catch { throw 1; } } catch {}
    return metric.value;
  }, true],
  ["return still enters finally", (gate, metric) => {
    try { if (gate.value) return 0; } finally { void metric.value; }
  }, true],
  ["throw still enters finally", (gate, metric) => {
    try { if (gate.value) throw 0; } finally { void metric.value; }
  }, true, true],
  ["return bypasses code after finally", (gate, metric) => {
    try { if (gate.value) return 0; } finally { void 0; }
    return metric.value;
  }, false],
  ["rest of catch", (gate, metric) => {
    try { throw 0; } catch { if (gate.value) return 0; return metric.value; }
  }, false],
  ["rest of finally", (gate, metric) => {
    try { void 0; } finally { if (gate.value) return 0; void metric.value; }
  }, false],
  ["finally overrides completion with break", (gate, metric) => {
    done: { try { if (gate.value) throw 0; } finally { break done; } }
    return metric.value;
  }, true],
];

for (const [name, evaluate, tracksWhenTrue, throwsWhenTrue = false] of cases) {
  for (const gateValue of [false, true]) {
    const gate = ref(gateValue);
    const metric = ref(7);
    const targets = new Set();
    const label = computed(() => evaluate(gate, metric), {
      onTrack: ({ target, key }) => { if (key === "value") targets.add(target); },
    });
    if (gateValue && throwsWhenTrue) {
      assert.throws(() => label.value, (error) => error === 0 || error === 1, name);
    } else {
      assert.doesNotThrow(() => label.value, name);
    }
    assert.ok(targets.has(gate), name);
    assert.equal(targets.has(metric), !gateValue || tracksWhenTrue, name + ": " + gateValue);
  }
}
console.log("exceptional-guards: " + cases.length * 2 + " cases on Vue " + version);
