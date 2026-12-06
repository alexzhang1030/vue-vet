import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { nextTick } from 'vue'

const example = fileURLToPath(new URL('.', import.meta.url))
const repo = mkdtempSync(join(tmpdir(), 'vue-vet-watch-effect-'))
let runnerTemp
const cli = process.env.VUE_VET_BIN ?? join(example, 'node_modules', '.bin', 'vue-vet')
const rule = 'vue-vet/reactivity/no-after-await-watch-effect-dependency'
const hashes = {
  accepted: '079f538d4a715c07317e6803b98d70642d95afc3f9ace58a77a9f1ea25a0c1d2',
  regression: 'b710a2a552192bd280f82ff99bd22d5f781a7af2016da3feabb03b6d8a840705',
  fixed: '46dffc2f54eebebf78f07eb836004842f9b21145656b9c1e0a2412c4fa625b6b',
}

function run(command, args, status, env = process.env) {
  const result = spawnSync(command, args, { cwd: repo, env, encoding: 'utf8' })
  if (result.error)
    throw result.error
  assert.equal(result.status, status, `${command} ${args.join(' ')}\n${result.stdout}\n${result.stderr}`)
  return result.stdout
}

function git(...args) {
  return run('git', ['-c', 'user.name=Vue Vet fixture', '-c', 'user.email=fixture@example.invalid',
    '-c', 'commit.gpgsign=false', ...args], 0).trim()
}

function useCase(name) {
  const source = join(example, 'cases', `${name}.js.txt`)
  const hash = createHash('sha256').update(readFileSync(source)).digest('hex')
  assert.equal(hash, hashes[name], `${name} fixture changed`)
  copyFileSync(source, join(repo, 'src/counter.js'))
}

async function runtime(name, expectedValue) {
  const source = pathToFileURL(join(repo, 'src/counter.js'))
  source.searchParams.set('scenario', name)
  const { useDelayedCounter } = await import(source.href)
  const { count, visible, stop } = useDelayedCounter()
  try {
    await nextTick()
    await Promise.resolve()
    assert.equal(visible.value, 0, `${name}: initial value`)
    count.value = 1 // Simulates the click's change to the source ref.
    await nextTick()
    await Promise.resolve()
    assert.equal(visible.value, expectedValue, `${name}: value after change`)
    console.log(`Runtime (${name}): count 0 → 1; visible 0 → ${visible.value}`)
  }
  finally {
    stop()
  }
}

try {
  mkdirSync(join(repo, 'src'))
  mkdirSync(join(repo, 'scripts'))
  symlinkSync(join(example, 'node_modules'), join(repo, 'node_modules'), 'junction')
  writeFileSync(join(repo, 'package.json'), '{"private":true,"type":"module","dependencies":{"vue":"3.5.26"}}\n')
  writeFileSync(join(repo, '.gitignore'), 'node_modules/\n')
  writeFileSync(join(repo, 'vue-vet.toml'), 'version = 1\npractice = "off"\n')
  // Keep a known, independent legacy warning in the accepted baseline.
  const legacy = readFileSync(join(example, 'cases/regression.js.txt'), 'utf8')
    .replaceAll('useDelayedCounter', 'useLegacyCounter')
  writeFileSync(join(repo, 'src/legacy.js'), legacy)
  writeFileSync(join(repo, 'src/copy.js'), 'export const label = "Counter"\n')
  copyFileSync(join(example, 'gate.mjs'), join(repo, 'scripts/vue-vet-gate.mjs'))
  useCase('accepted')
  console.log(run(cli, ['--version'], 0).trim())
  const original = JSON.parse(run(cli, ['.', '--format', 'json', '--no-cache', '--write-baseline', 'vue-vet-baseline.json'], 0))
  assert.deepEqual(original.diagnostics.map(d => [d.file, d.rule_id]), [['src/legacy.js', rule]])
  git('init', '--quiet')
  git('add', '.')
  git('commit', '--quiet', '-m', 'Accepted counter with one legacy diagnostic')
  const base = git('rev-parse', 'HEAD')
  const gate = join(repo, 'trusted-gate.mjs')
  writeFileSync(gate, `${git('show', `${base}:scripts/vue-vet-gate.mjs`)}\n`)

  function runGate(name, expected) {
    const summary = join(repo, 'job-summary.md')
    rmSync(summary, { force: true })
    const env = { ...process.env, BASE_SHA: base, VUE_VET_BIN: cli, GITHUB_STEP_SUMMARY: summary }
    const stdout = run(process.execPath, [gate], expected, env)
    const markdown = readFileSync(summary, 'utf8')
    assert.doesNotMatch(markdown, /src\/legacy\.js/)
    assert.match(markdown, /### Vue Vet/)
    if (expected === 1) {
      assert.match(markdown, /src\/counter\.js:8:\d+ \[warning\]/)
      assert.match(markdown, new RegExp(rule))
      assert.match(stdout, /1 diagnostic\(s\)/)
    }
    else {
      assert.match(stdout, /0 diagnostic\(s\)/)
    }
    console.log(`Gate (${name}): exit ${expected}`)
  }

  await runtime('accepted', 1)
  runGate('accepted', 0)
  writeFileSync(join(repo, 'src/copy.js'), 'export const label = "Click counter"\n')
  runGate('benign copy edit', 0)
  await runtime('benign-copy', 1)

  useCase('regression')
  await runtime('reported behavior', 0)
  runGate('regression', 1)
  // Regenerating a baseline on the candidate would accept its new finding.
  // The actual gate reads only the file captured in the original base commit.
  run(cli, ['.', '--write-baseline', 'vue-vet-baseline.json', '--no-cache'], 0)
  run(cli, ['.', '--baseline', 'vue-vet-baseline.json', '--no-cache', '--deny-warnings'], 0)
  runGate('regression with regenerated head baseline', 1)

  if (process.argv.includes('--workflow')) {
    const workflow = readFileSync(join(example, 'workflow.example.yml'), 'utf8')
    const step = workflow.split('        run: |\n').at(-1).split('\n').map(line => line.slice(10)).join('\n')
    assert.ok(step.includes('npm install'), 'Expected the workflow run block')
    runnerTemp = mkdtempSync(join(tmpdir(), 'vue-vet-actions-'))
    const workflowEnv = { ...process.env, BASE_SHA: base, RUNNER_TEMP: runnerTemp }
    delete workflowEnv.VUE_VET_BIN
    assert.match(run('bash', ['-e', '-o', 'pipefail', '-c', step], 1, workflowEnv), /1 diagnostic\(s\)/)
    useCase('fixed')
    assert.match(run('bash', ['-e', '-o', 'pipefail', '-c', step], 0, workflowEnv), /0 diagnostic\(s\)/)
    console.log('Exact GitHub Actions shell step: regression 1, fixed 0')
  }

  // An incomplete scan must not pass, even if no supported warning is found.
  writeFileSync(join(repo, 'src/broken.js'), 'const =\n')
  const failedScan = spawnSync(process.execPath, [gate], {
    cwd: repo, env: { ...process.env, BASE_SHA: base, VUE_VET_BIN: cli }, encoding: 'utf8',
  })
  assert.equal(failedScan.status, 2, failedScan.stdout ?? failedScan.error?.message)
  assert.match(failedScan.stderr, /did not produce a complete JSON v1 scan/)
  rmSync(join(repo, 'src/broken.js'))
  console.log('Gate (incomplete scan): exit 2')

  useCase('fixed')
  await runtime('application fix', 1)
  runGate('application fix', 0)
  assert.equal(git('rev-parse', 'HEAD'), base)
}
finally {
  rmSync(repo, { recursive: true, force: true })
  if (runnerTemp)
    rmSync(runnerTemp, { recursive: true, force: true })
}
