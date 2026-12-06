import assert from 'node:assert/strict'
import { once } from 'node:events'
import { test } from 'node:test'
import { chromium } from 'playwright'
import { startDemo } from './server.mjs'

const hook = (record, phase, label) => record.events.filter(e => e.phase === phase && e.probe.label === label)

async function visible(page) {
  return [await page.locator('[data-count]').textContent(), await page.locator('[data-parity]').textContent()]
}

async function capture(page, amount, action) {
  await page.getByRole('button', { name: amount, exact: true }).click()
  await page.waitForFunction(name => JSON.parse(document.getElementById('trace').textContent || '{}').action === name, action)
  const report = JSON.parse(await page.locator('#trace').textContent())
  assert.equal(report.dropped, 0)
  return report
}

test('actual +2 click keeps the badge identical and avoids a downstream run and update', async () => {
  const { server, origin } = await startDemo()
  let browser
  try {
    browser = await chromium.launch({ executablePath: process.env.VUE_VET_CHROMIUM })
    const context = await browser.newContext()
    const externalRequests = []
    const errors = []
    await context.route('**/*', async (route) => {
      const url = new URL(route.request().url())
      if (url.origin === origin)
        await route.continue()
      else {
        externalRequests.push(url.origin)
        await route.abort()
      }
    })
    const fresh = await context.newPage()
    const stable = await context.newPage()
    for (const page of [fresh, stable])
      page.on('pageerror', error => errors.push(error.message))
    await fresh.goto(`${origin}/?record=1`)
    await stable.goto(`${origin}/?record=1&stable=1`)
    assert.deepEqual(await visible(fresh), ['0', 'Even'])
    assert.deepEqual(await visible(stable), ['0', 'Even'])
    const first = await capture(fresh, '+2', 'increment.two')
    const second = await capture(stable, '+2', 'increment.two')
    assert.deepEqual(await visible(fresh), ['2', 'Even'])
    assert.deepEqual(await visible(stable), ['2', 'Even'])

    for (const report of [first, second]) {
      // Vue's exact object identity binds the observed set operation and
      // subsequent get to the same app-registered counter ref.
      const [write] = hook(report, 'trigger', 'badge.computed')
      const [read] = hook(report, 'track', 'badge.computed')
      assert.equal(write.operation, 'set')
      assert.equal(write.key, 'value')
      assert.equal(write.source.label, 'counter')
      assert.equal(write.source.location.file, 'runtime/reactivity-tracer/demo/app.mjs')
      assert.equal(read.source.id, write.source.id)
      assert.equal(hook(report, 'run', 'badge.computed').length, 1)

      // Vue 3.5.26 can notify computed dependents without handing their
      // hooks a target. Those are not direct object-identity event edges.
      const notifications = [
        ...hook(report, 'trigger', 'badge.effect'),
        ...hook(report, 'trigger', 'badge.render'),
      ]
      assert.equal(notifications.length, 2)
      assert.ok(notifications.every(event => event.source === null))
    }
    const [effectRead] = hook(first, 'track', 'badge.effect')
    const [renderRead] = hook(first, 'track', 'badge.render')
    assert.equal(effectRead.source.label, 'badge.result')
    assert.equal(renderRead.source.id, effectRead.source.id)
    assert.equal(hook(first, 'run', 'badge.effect').length, 1)
    assert.equal(hook(first, 'updated', 'badge.render').length, 1)
    assert.equal(hook(second, 'run', 'badge.effect').length, 0)
    assert.equal(hook(second, 'updated', 'badge.render').length, 0)

    // A +1 legitimately changes the badge: both builds still update.
    const [freshOdd, stableOdd] = [
      await capture(fresh, '+1', 'increment.one'),
      await capture(stable, '+1', 'increment.one'),
    ]
    for (const report of [freshOdd, stableOdd]) {
      assert.equal(hook(report, 'run', 'badge.effect').length, 1)
      assert.equal(hook(report, 'updated', 'badge.render').length, 1)
    }
    assert.deepEqual(await visible(fresh), ['3', 'Odd'])
    assert.deepEqual(await visible(stable), ['3', 'Odd'])

    await stable.getByRole('button', { name: 'Disable tracing' }).click()
    await stable.getByRole('button', { name: '+1', exact: true }).click()
    assert.deepEqual(await visible(stable), ['4', 'Even'])
    assert.equal(await stable.locator('#trace').textContent(), '')
    await fresh.goto(origin)
    await fresh.getByRole('button', { name: '+2', exact: true }).click()
    assert.deepEqual(await visible(fresh), ['2', 'Even'])
    assert.equal(await fresh.locator('#trace').textContent(), '')
    assert.deepEqual(externalRequests, [])
    assert.deepEqual(errors, [])
  }
  finally {
    await browser?.close()
    server.close()
    await once(server, 'close')
  }
})
