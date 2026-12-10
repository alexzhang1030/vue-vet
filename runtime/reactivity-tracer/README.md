# Opt-in runtime reactivity tracer

Use this experimental browser helper when you need to know what actually
happened after one Vue interaction. It observes explicitly attached Vue
**development** hooks. It is independent of Vue Vet's Rust CLI, static
tracer, JSON report, and PR gate. No package is published by this example.

## See it in a browser

```sh
cd runtime/reactivity-tracer
npm ci --ignore-scripts
npm run demo
```

Open [fresh computed object](http://127.0.0.1:4173/?record=1) and
[stable computed object](http://127.0.0.1:4173/?record=1&stable=1). Click
**+2** in both. The counter and parity badge are the same, but the local trace
shows a difference in work. **+1** is the control: the badge changes in both.
Remove `record=1` or click **Disable tracing** to stop collecting. The demo
server listens only on loopback; the app and recorder make no external
requests. JS, Vue and the demo page are served locally.

This browser example is our reduction of the object-returning computed
workflow in Vue's [Computed Stability guide](https://vuejs.org/guide/best-practices/performance.html#computed-stability),
not a performance benchmark or a claim about an unrelated production app.
Measured in Chrome for Testing 149.0.7827.55 with Vue 3.5.26:

| Actual click from 0 | Fresh result object | Stable result object |
| --- | ---: | ---: |
| Counter / visible badge after **+2** | 2 / Even | 2 / Even |
| Computed trigger and getter entry | 1 each | 1 each |
| Downstream trigger notifications (effect, badge render) | 1 each | 1 each |
| Downstream effect body entries | 1 | 0 |
| Child badge `onUpdated` calls | 1 | 0 |

How to read the trace: the computed's `trigger` reports a `set` on the
registered `counter` ref. Its `track` then sees a `get` on the same source
ID. In the fresh-object run, the effect and render `track` events read the
same registered `badge.result` computed ID. The downstream `trigger` hooks
in this Vue version did **not** supply target identity, so the report leaves
those event sources `null`. Do not substitute the later reads for proof of
the missing trigger target. The measured gain is avoiding the effect body
and child update, **not** fewer notifications, fewer computed evaluations,
faster frames, or zero application renders.

## Bring it into an application

Copy [tracer.mjs](./tracer.mjs) into your dev tooling. The module has no
runtime dependencies, network client, storage, console logger, or global hook.
Use a development build of Vue. For example in Vite, load it before mounting
only when both dev mode and an explicit opt-in are set:

```js
let trace
if (import.meta.env.DEV && import.meta.env.VITE_VUE_VET_TRACE === '1') {
  const { createReactivityTracer } = await import('./vue-vet-tracer.mjs')
  trace = createReactivityTracer({ enabled: true, maxEvents: 256 })
}
// Pass trace explicitly to the few setup functions you want to investigate.
```

Inside a component's synchronous setup, explicitly annotate a binding and
connect whichever probes you need. The Vue hooks below come from the same
Vue instance as the application:

```js
const count = ref(0)
trace?.source('counter', count, { file: 'src/Counter.vue' })
const getter = trace?.probe('computed', 'badge.computed', { file: 'src/Counter.vue' })
const parity = computed(
  () => trace ? trace.run(getter, () => count.value % 2) : count.value % 2,
  trace?.debugHooks(getter),
)
trace?.source('badge.result', parity, { file: 'src/Counter.vue' })

const effect = trace?.probe('effect', 'badge.effect')
watchEffect(() => {
  const read = () => { void parity.value }
  return trace ? trace.run(effect, read) : read()
}, trace?.debugHooks(effect))

const render = trace?.probe('render', 'badge.render')
trace?.bindRender(render, { onRenderTracked, onRenderTriggered, onUpdated })
```

Around one action, call `trace.start('increment.two')`, perform the state
change, await Vue's `nextTick()` (and any known task that belongs in this
window), then call `trace.finish()` in a `finally` block. Inspect or export the
returned object **locally**. Only one recording window can be active. Call
`trace.dispose()` to discard an active recording and make installed callbacks
inert; Vue's normal unmount/stop lifecycle still owns the hooks and effects.
No full app instrumentation is required.

- `source(label, target, location?)` registers a ref, computed, or a raw
  reactive object (use `toRaw` for a proxy). Matching uses the debugger
  event's exact target identity. Unregistered or unavailable sources remain
  unknown. Probe and source IDs are recorder-local, not stable across runs.
- `debugHooks(probe)` supplies Vue `onTrack` and `onTrigger` options.
  `run(probe, fn)` returns the callback result unmodified and records body
  **entry**, not completion. `bindRender` adds Vue render debug hooks and
  `onUpdated`; an update is not proof the DOM changed.
- Export v1 contains sequence, operation/phase, and registered probe/source
  metadata. There are no clock times, runtime values, raw targets, stacks,
  arbitrary property or collection keys; the literal key `value` is allowed
  only on registered targets. Labels and optional repo-relative file/line are
  **author-supplied** static metadata, not inferred stack frames. Do not put
  user data in them. Default capacity is 256, max 1024 events; `dropped`
  indicates a truncated capture. Do not infer missing work from a truncated
  window or from an uninstrumented dependency.

## Verify

```sh
npm ci --ignore-scripts
npx --no-install playwright install --with-deps --only-shell chromium
npm test
# Or point at a preinstalled Chrome Headless Shell:
VUE_VET_CHROMIUM=/absolute/path/to/chrome-headless-shell npm test
```

The tests click both variants in a real browser and independently compare DOM
output, debugger source identities, effect body entries and Vue update hooks.
They also check the genuine **+1** change, disabled/disposed recording,
the redacted bounded payload, and zero external requests from the demo page.
