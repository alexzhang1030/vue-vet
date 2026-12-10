import {
  computed, createApp, h, nextTick, onRenderTracked, onRenderTriggered, onUpdated, ref, watchEffect,
} from '/vue.mjs'
import { createReactivityTracer } from '/tracer.mjs'

const query = new URLSearchParams(location.search)
const stable = query.get('stable') === '1'
const tracer = createReactivityTracer({ enabled: query.get('record') === '1' })
const file = 'runtime/reactivity-tracer/demo/app.mjs'
const count = ref(0)
tracer.source('counter', count, { file })
const computedProbe = tracer.probe('computed', 'badge.computed', { file })
const effectProbe = tracer.probe('effect', 'badge.effect', { file })
const parity = computed(previous => tracer.run(computedProbe, () => {
  const even = count.value % 2 === 0
  if (stable && previous?.even === even)
    return previous
  return { even }
}), tracer.debugHooks(computedProbe))
tracer.source('badge.result', parity, { file })

const Badge = {
  setup() {
    const renderProbe = tracer.probe('render', 'badge.render', { file })
    tracer.bindRender(renderProbe, { onRenderTracked, onRenderTriggered, onUpdated })
    return () => h('output', { 'data-parity': '' }, parity.value.even ? 'Even' : 'Odd')
  },
}

const app = createApp({
  setup() {
    watchEffect(() => tracer.run(effectProbe, () => {
      // Represents work in an actual subscribed effect. Observable UI is the
      // separate child component, not a synthesised read of our trace data.
      void parity.value.even
    }), tracer.debugHooks(effectProbe))

    async function increment(amount) {
      tracer.start(amount === 2 ? 'increment.two' : 'increment.one')
      count.value += amount
      await nextTick()
      const trace = tracer.finish()
      document.getElementById('trace').textContent = trace === null ? '' : JSON.stringify(trace, null, 2)
    }

    function disposeTrace() {
      tracer.dispose()
      document.getElementById('trace').textContent = ''
    }

    return () => h('main', [
      h('h1', 'Counter parity badge'),
      h('button', { onClick: () => increment(2) }, '+2'),
      h('button', { onClick: () => increment(1) }, '+1'),
      h('button', { onClick: disposeTrace }, 'Disable tracing'),
      h('p', ['Counter: ', h('output', { 'data-count': '' }, String(count.value))]),
      h('p', ['Parity: ', h(Badge)]),
    ])
  },
})
app.mount('#app')
