import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createReactivityTracer } from './tracer.mjs'

test('default-disabled recorder does not install render hooks or capture', () => {
  const recorder = createReactivityTracer()
  const shouldNotBind = () => assert.fail('disabled recorder installed a hook')
  const render = recorder.probe('render', 'badge')
  assert.equal(render, null)
  recorder.bindRender(render, {
    onRenderTracked: shouldNotBind, onRenderTriggered: shouldNotBind, onUpdated: shouldNotBind,
  })
  assert.deepEqual(recorder.debugHooks(render), {})
  assert.equal(recorder.run(render, () => 17), 17)
  assert.equal(recorder.start('interaction'), false)
  assert.equal(recorder.finish(), null)
})

test('bounded report uses registered identity but never copies values or dynamic keys', () => {
  const recorder = createReactivityTracer({ enabled: true, maxEvents: 3 })
  const target = { customer: 'sensitive-target-payload' }
  const sourceId = recorder.source('counter', target, { file: 'src/Counter.vue', line: 8 })
  assert.equal(recorder.source('duplicate', target), sourceId)
  const probe = recorder.probe('computed', 'badge')
  const { onTrack, onTrigger } = recorder.debugHooks(probe)
  onTrack({ target, type: 'get', key: 'value' })
  assert.equal(recorder.start('change'), true)
  assert.throws(() => recorder.start('other'), /already active/)
  onTrigger({ target, type: 'set', key: 'value', oldValue: 'sensitive-old', newValue: 'sensitive-new' })
  onTrack({ target, type: 'get', key: 'sensitive-dynamic-key' })
  onTrack({ target: { user: 'sensitive-unknown' }, type: 'unexpected-operation', key: Symbol('sensitive') })
  recorder.run(probe, () => 'sensitive-return')
  const report = recorder.finish()
  assert.equal(report.schema_version, 1)
  assert.equal(report.events.length, 3)
  assert.equal(report.dropped, 1)
  assert.equal(report.events[0].source.id, sourceId)
  assert.deepEqual(report.events[0].source.location, { file: 'src/Counter.vue', line: 8 })
  assert.equal(report.events[0].operation, 'set')
  assert.equal(report.events[0].key, 'value')
  assert.equal(report.events[1].key, null)
  assert.equal(report.events[2].source, null)
  assert.equal(report.events[2].operation, null)
  assert.doesNotMatch(JSON.stringify(report), /sensitive|unexpected-operation/)
  assert.equal(recorder.finish(), null)
})

test('disposing discards active data and makes callbacks already installed inert', () => {
  const recorder = createReactivityTracer({ enabled: true })
  const render = recorder.probe('render', 'badge')
  let trigger
  let updated
  recorder.bindRender(render, {
    onRenderTracked() {},
    onRenderTriggered(hook) { trigger = hook },
    onUpdated(hook) { updated = hook },
  })
  recorder.start('before')
  trigger({})
  recorder.dispose()
  updated()
  trigger({})
  assert.equal(recorder.start('after'), false)
  assert.equal(recorder.finish(), null)
  assert.throws(() => createReactivityTracer({ maxEvents: 1025 }), RangeError)
})

test('location metadata does not allow absolute or parent paths', () => {
  const recorder = createReactivityTracer({ enabled: true })
  for (const file of ['/home/alex/private.vue', '../private.vue', 'src/../private.vue', 'C:\\src\\x.vue'])
    assert.throws(() => recorder.probe('render', 'badge', { file }), /repository-relative/)
})
