// Runs the e2e suites one after another (they share the nested display and the driver port) and prints a summary.
// Each suite's output goes to <out-dir>/<suite>.log, its screenshots to <out-dir>/<suite>/, the table to summary.txt.
// Usage: node app/e2e/run.mjs [out-dir] [suite ...]   (RECSKY_APP=<binary> to test another build, e.g. the AppImage)
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const SUITES = ['record', 'quit', 'crash', 'transcribe']
const here = path.dirname(fileURLToPath(import.meta.url))
const out = path.resolve(process.argv[2] || 'e2e-out')
const picked = process.argv.slice(3)
const unknown = picked.filter((name) => !SUITES.includes(name))
if (unknown.length) {
  console.error(`unknown suite: ${unknown.join(', ')} (known: ${SUITES.join(', ')})`)
  process.exit(2)
}
fs.mkdirSync(out, { recursive: true })
const rows = []
for (const suite of picked.length ? picked : SUITES) {
  const started = Date.now()
  process.stdout.write(`${suite} … `)
  const run = spawnSync(process.execPath, [path.join(here, `${suite}.mjs`), path.join(out, suite)], { encoding: 'utf8', timeout: 10 * 60_000 })
  const text = `${run.stdout || ''}${run.stderr || ''}`
  fs.writeFileSync(path.join(out, `${suite}.log`), text)
  const counts = /(\d+) passed, (\d+) failed\s*$/.exec(text.trim())
  const passed = counts ? Number(counts[1]) : 0
  const failedCount = counts ? Number(counts[2]) : 1
  const ok = run.status === 0 && counts && failedCount === 0
  const seconds = Math.round((Date.now() - started) / 1000)
  rows.push({ suite, ok, passed, failed: failedCount, seconds, fails: text.split('\n').filter((line) => line.startsWith('FAIL')) })
  console.log(`${ok ? 'ok' : 'FAILED'} (${passed} passed, ${failedCount} failed, ${seconds} s)`)
}
const lines = [`app: ${process.env.RECSKY_APP || 'target/debug/recsky'}`, '', 'suite      result  passed  failed  time']
for (const row of rows) lines.push(`${row.suite.padEnd(10)} ${(row.ok ? 'ok' : 'FAILED').padEnd(7)} ${String(row.passed).padStart(6)}  ${String(row.failed).padStart(6)}  ${String(row.seconds).padStart(3)} s`)
const total = rows.reduce((sum, row) => sum + row.passed, 0)
const bad = rows.filter((row) => !row.ok)
lines.push('', `${total} checks passed in ${rows.length - bad.length}/${rows.length} suites`)
for (const row of bad) lines.push('', `${row.suite}:`, ...row.fails)
fs.writeFileSync(path.join(out, 'summary.txt'), `${lines.join('\n')}\n`)
console.log(`\n${lines.join('\n')}`)
process.exit(bad.length ? 1 : 0)
