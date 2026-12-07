// A read can be tracked even when the computed body has no explicit member read.
import assert from "node:assert/strict";
import { computed, ref, version, watchEffect } from "vue";
assert.equal(version, "3.5.40");

const state = ref(7);
class Snapshot {
  constructor() { this.value = state.value; }
}
function tag() { return state.value; }
const iterable = {
  *[Symbol.iterator]() { yield state.value; },
};
const object = { get value() { return state.value; } };

for (const [name, run] of [
  ["constructor", () => new Snapshot().value],
  ["tagged template", () => tag`tag`],
  ["array spread", () => [...iterable].join("")],
  ["object spread", () => ({ ...object }).value],
  ["iterator", () => { for (const value of iterable) return value; }],
]) {
  const tracked = [];
  const result = computed(run, {
    onTrack: (event) => tracked.push([event.target, event.key]),
  });
  assert.equal(Number(result.value), 7, name);
  assert.ok(tracked.some(([target, key]) => target === state && key === "value"), name);
}

const tracked = [];
let pending;
const stop = watchEffect(() => {
  pending = (async () => {
    await 0;
    return new Snapshot().value;
  })();
}, { onTrack: (event) => tracked.push(event.target) });
try {
  assert.equal(await pending, 7);
  assert.ok(!tracked.includes(state), "constructor after suspension does not track");
} finally {
  stop();
}
console.log("implicit evaluation: five hidden reads and an after-await control match Vue 3.5.40");
