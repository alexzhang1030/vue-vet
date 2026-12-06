import { spawnSync } from 'node:child_process'
import { appendFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

function run(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 })
  if (result.error || result.status === null)
    throw result.error ?? new Error(`${command} did not exit normally`)
  return result
}

function gate(temp) {
  const sha = process.env.BASE_SHA
  if (!sha || !/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(sha))
    throw new Error('Set BASE_SHA to the full, fetched pull request base commit')
  const base = run('git', ['rev-parse', '--verify', '--end-of-options', `${sha}^{commit}`])
  if (base.status !== 0 || base.stdout.trim() !== sha)
    throw new Error('BASE_SHA did not resolve to the expected commit')

  const baseline = run('git', ['show', `${sha}:vue-vet-baseline.json`])
  if (baseline.status !== 0)
    throw new Error('The trusted base commit must contain vue-vet-baseline.json')
  const baselinePath = join(temp, 'vue-vet-baseline.json')
  writeFileSync(baselinePath, baseline.stdout)

  const scan = run(process.env.VUE_VET_BIN ?? 'vue-vet', [
    '.', '--format', 'json', '--no-cache', '--deny-warnings', '--baseline', baselinePath,
  ])
  const report = JSON.parse(scan.stdout)
  if ((scan.status !== 0 && scan.status !== 1) || report.schema_version !== 1
    || report.ok !== true || report.evidence?.status !== 'complete'
    || report.project?.complete !== true || report.project.analyzed_file_count < 1
    || !Array.isArray(report.diagnostics))
    throw new Error('Vue Vet did not produce a complete JSON v1 scan')

  const details = report.diagnostics.map(d =>
    `${d.file}:${d.span.line}:${d.span.column} [${d.severity}] ${d.rule_id} ${d.message}`)
  const summary = [
    `Base ${sha}; ${report.project.analyzed_file_count} file(s); ${details.length} diagnostic(s)`,
    ...details,
  ].flatMap(line => line.split(/\r\n?|\n/))
  for (const line of summary)
    console.log(`Vue Vet: ${line}`)
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### Vue Vet\n\n${summary.map(line => `    ${line}`).join('\n')}\n`)
  return scan.status
}

const temp = mkdtempSync(join(tmpdir(), 'vue-vet-gate-'))
try {
  process.exitCode = gate(temp)
}
catch (error) {
  console.error(`Vue Vet gate could not run: ${error.message}`)
  process.exitCode = 2
}
finally {
  rmSync(temp, { recursive: true, force: true })
}
