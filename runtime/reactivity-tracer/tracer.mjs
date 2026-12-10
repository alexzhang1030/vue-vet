// An opt-in Vue dev-hook recorder. Does not read DOM, clocks, or state values.
const operations = new Set(['get', 'has', 'iterate', 'set', 'add', 'delete', 'clear'])
const kinds = new Set(['computed', 'effect', 'render'])
const token = /^[A-Za-z][A-Za-z0-9_.:-]{0,63}$/
const pathToken = /^[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)*$/

function staticLabel(label) {
  if (typeof label !== 'string' || !token.test(label))
    throw new TypeError('Use a static tracer label of at most 64 ASCII characters')
  return label
}

function staticLocation(location) {
  if (location === undefined)
    return null
  const { file, line } = location
  if (typeof file !== 'string' || file.length > 160 || !pathToken.test(file)
    || file.split('/').some(part => part === '.' || part === '..')
    || (line !== undefined && (!Number.isSafeInteger(line) || line < 1)))
    throw new TypeError('Use a static repository-relative file and optional positive line')
  return Object.freeze(line === undefined ? { file } : { file, line })
}

/**
 * Pass enabled only from a development build and after an explicit app opt-in.
 * Does not install hooks globally. Export is local: finish() returns a DTO;
 * no transport, storage, logging, clock or DOM access is included.
 */
export function createReactivityTracer({ enabled = false, maxEvents = 256 } = {}) {
  if (!Number.isSafeInteger(maxEvents) || maxEvents < 1 || maxEvents > 1024)
    throw new RangeError('maxEvents must be between 1 and 1024')

  const sources = new WeakMap()
  const probes = new WeakMap()
  let nextId = 1
  let active = null
  let closed = enabled !== true

  function metadata(kind, label, location) {
    return Object.freeze({ id: nextId++, kind, label: staticLabel(label), location: staticLocation(location) })
  }

  function append(phase, handle, event) {
    if (active === null)
      return
    const probe = probes.get(handle)
    if (!probe)
      return
    if (active.events.length === maxEvents) {
      active.dropped += 1
      return
    }
    const bareTarget = event?.target
    const source = bareTarget ? (sources.get(bareTarget) ?? null) : null
    active.events.push({
      seq: active.events.length + 1,
      phase,
      probe,
      source,
      operation: operations.has(event?.type) ? event.type : null,
      // Never export dynamic keys (including symbols), targets, old/new values,
      // effects, stack traces or any other data supplied by the Vue event.
      key: source !== null && event?.key === 'value' ? 'value' : null,
    })
  }

  function debugHooks(handle) {
    if (closed || !probes.has(handle))
      return {}
    return {
      onTrack(event) { append('track', handle, event) },
      onTrigger(event) { append('trigger', handle, event) },
    }
  }

  return Object.freeze({
    source(label, target, location) {
      if (closed)
        return null
      if (!target || typeof target !== 'object')
        throw new TypeError('Register a ref/computed object or the raw reactive target')
      if (!sources.has(target))
        sources.set(target, metadata('source', label, location))
      return sources.get(target).id
    },
    probe(kind, label, location) {
      if (closed)
        return null
      if (!kinds.has(kind))
        throw new TypeError('Expected a computed, effect or render probe')
      const handle = Object.freeze({})
      probes.set(handle, metadata(kind, label, location))
      return handle
    },
    debugHooks,
    run(handle, fn) {
      append('run', handle)
      return fn()
    },
    bindRender(handle, { onRenderTracked, onRenderTriggered, onUpdated }) {
      if (closed || probes.get(handle)?.kind !== 'render')
        return
      const { onTrack, onTrigger } = debugHooks(handle)
      onRenderTracked(onTrack)
      onRenderTriggered(onTrigger)
      onUpdated(() => append('updated', handle))
    },
    start(label) {
      if (closed)
        return false
      if (active !== null)
        throw new Error('A tracer action is already active')
      active = { schema_version: 1, action: staticLabel(label), events: [], dropped: 0 }
      return true
    },
    finish() {
      const result = active
      active = null
      return result
    },
    dispose() {
      active = null
      closed = true
    },
  })
}
