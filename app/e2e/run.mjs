// Runs the e2e suites side by side and prints a summary.
// Each suite's output goes to <out-dir>/<suite>.log, its screenshots to <out-dir>/<suite>/, the table to summary.txt.
// Usage: node app/e2e/run.mjs [out-dir] [suite ...]   (RECSKY_APP=<binary> to test another build, e.g. the AppImage)
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const SUITES = ['record', 'quit', 'crash', 'transcribe', 'delete']
const here = path.dirname(fileURLToPath(import.meta.url))
const out = path.resolve(process.argv[2] || 'e2e-out')
const picked = process.argv.slice(3)
const unknown = picked.filter((name) => !SUITES.includes(name))
if (unknown.length) {
  console.error(`unknown suite: ${unknown.join(', ')} (known: ${SUITES.join(', ')})`)
  process.exit(2)
}
fs.mkdirSync(out, { recursive: true })
// Side by side: each suite has its own D-Bus session (the app is single-instance), display, driver port and temp folders.
// The bus starts no services: a second portal or gvfs would reach for the mounts of the user's own session.
const busConfig = path.join(out, 'dbus.conf')
fs.writeFileSync(busConfig, `<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
`)
const run = (suite) =>
  new Promise((resolve) => {
    const started = Date.now()
    const n = SUITES.indexOf(suite)
    const env = { ...process.env, RECSKY_E2E_OWN_BUS: '1', DISPLAY_NUM: String(91 + n), WD_PORT: String(4450 + n * 2) }
    const child = spawn('dbus-run-session', ['--config-file', busConfig, '--', process.execPath, path.join(here, `${suite}.mjs`), path.join(out, suite)], { env, timeout: 10 * 60_000 })
    let text = ''
    for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (chunk) => (text += chunk))
    child.on('error', (error) => (text += String(error)))
    child.on('close', (status) => {
      fs.writeFileSync(path.join(out, `${suite}.log`), text)
      const counts = /^(\d+) passed, (\d+) failed$/m.exec(text)
      const passed = counts ? Number(counts[1]) : 0
      const failedCount = counts ? Number(counts[2]) : 1
      const ok = status === 0 && Boolean(counts) && failedCount === 0
      const seconds = Math.round((Date.now() - started) / 1000)
      console.log(`${suite} … ${ok ? 'ok' : 'FAILED'} (${passed} passed, ${failedCount} failed, ${seconds} s)`)
      resolve({ suite, ok, passed, failed: failedCount, seconds, fails: text.split('\n').filter((line) => line.startsWith('FAIL')) })
    })
  })
const rows = await Promise.all((picked.length ? picked : SUITES).map(run))
const lines = [`app: ${process.env.RECSKY_APP || 'target/debug/recsky'}`, '', 'suite      result  passed  failed  time']
for (const row of rows) lines.push(`${row.suite.padEnd(10)} ${(row.ok ? 'ok' : 'FAILED').padEnd(7)} ${String(row.passed).padStart(6)}  ${String(row.failed).padStart(6)}  ${String(row.seconds).padStart(3)} s`)
const total = rows.reduce((sum, row) => sum + row.passed, 0)
const bad = rows.filter((row) => !row.ok)
lines.push('', `${total} checks passed in ${rows.length - bad.length}/${rows.length} suites`)
for (const row of bad) lines.push('', `${row.suite}:`, ...row.fails)
fs.writeFileSync(path.join(out, 'summary.txt'), `${lines.join('\n')}\n`)
console.log(`\n${lines.join('\n')}`)
process.exit(bad.length ? 1 : 0)
