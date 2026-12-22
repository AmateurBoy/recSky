// Phase 2: a recording of Russian and English speech is transcribed on its own after Stop, then a fresh run is cancelled.
// Needs recsky-transcriber next to the app (cargo build -p recsky-transcriber --features vulkan) and the models in
// $RECSKY_MODELS or ~/.local/share/recsky/models (rec models --download): the lab's own HOME has none, and this suite
// must not download 600 MB.
// Usage: node app/e2e/transcribe.mjs [out-dir]
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {
  APP, Lab, NullSink, REPO, SINK_WARMUP, check, failed, finish, info, playFile, playTone, preflight, readMeta, recordings, sleep,
} from './lib/harness.mjs'

const out = path.resolve(process.argv[2] || 'e2e-out/transcribe')
const FIXTURE = path.join(REPO, 'crates/transcribe/tests/fixtures/ru-en.wav')
const MODELS = process.env.RECSKY_MODELS || path.join(os.homedir(), '.local/share/recsky/models')
const PHASE = (p) => `document.querySelector('[data-testid=phase]').dataset.phase === '${p}'`
const ROW = (state) => `[...document.querySelectorAll('[data-testid=recent-item]')].some((li) => li.dataset.transcription === '${state}')`
// The stages the status line went through, sampled every 50 ms: a GPU run is over in a few seconds.
const WATCH_STAGES = `if (!window.__stages) {
  window.__stages = [];
  setInterval(() => {
    const s = document.querySelector('[data-testid=transcription]')?.dataset.stage;
    if (s && window.__stages[window.__stages.length - 1] !== s) window.__stages.push(s);
  }, 50);
}`

preflight()
const transcriber = path.join(path.dirname(APP), 'recsky-transcriber')
for (const [what, file] of [['the transcriber', transcriber], ['the VAD model', path.join(MODELS, 'ggml-silero-v5.1.2.bin')]]) {
  if (!fs.existsSync(file)) throw new Error(`missing ${what}: ${file}`)
}
process.env.RECSKY_MODELS = MODELS

const lab = new Lab('transcribe')
const sink = new NullSink('transcribe')
try {
  const root = lab.file('recordings')
  lab.settings({
    root, system: true, microphone: false, sink: sink.name, mic: null,
    transcription: { auto: true, language: 'auto', device: 'auto', model: null },
  })
  // Silence keeps the null sink awake, so the first words are not lost to its start-up timer.
  const quiet = playTone(sink.name, 440, 120, 0)
  await sleep(SINK_WARMUP)

  let app = await lab.launch()
  await app.run(WATCH_STAGES)
  check('auto transcription is on', await app.run("return document.querySelector('[data-testid=tr-auto]').checked"))
  check('the status says there is nothing to do', /нет задач/.test(await app.text('transcription')), await app.text('transcription'))
  const hint = await app.until('the GPU probe', "!/Проверка/.test(document.querySelector('[data-testid=tr-device-hint]').textContent)", 20000)
  const hintText = await app.text('tr-device-hint')
  check('the transcriber answers the probe', hint && !/не отвечает|не найден/.test(hintText), hintText)
  info(`device: ${hintText}`)
  check('the models folder is the one given', hintText.includes(MODELS), hintText)
  app.shot(out, '1-idle')

  await app.click('start')
  check('recording starts', await app.until('recording', PHASE('recording'), 15000))
  await sleep(1000)
  await playFile(sink.name, FIXTURE)
  await sleep(1500)
  await app.click('stop')
  check('recording stops', await app.until('idle', PHASE('idle'), 15000))

  // Stop puts the recording into the queue; the row and the status line follow the job.
  check('the job starts on its own', await app.until('a running or finished row', `${ROW('running')} || ${ROW('queued')} || ${ROW('done')}`, 10000))
  app.shot(out, '2-transcribing')
  const done = await app.until('the transcript', ROW('done'), 240000)
  check('the transcription finishes', done, JSON.stringify(await app.recent()))
  await app.click('tab-recordings')
  app.shot(out, '3-done')
  const stages = await app.run('return window.__stages')
  check('the status line showed the progress', stages.includes('transcribing'), stages.join(' → '))
  check('the status line is idle again', await app.until('idle status', "document.querySelector('[data-testid=transcription]').dataset.stage === 'idle'", 5000))
  check('the row offers the text', await app.exists('open-transcript'))
  const badge = await app.text('tr-badge')
  check('the badge names both languages', /русский/i.test(badge) && /англ/i.test(badge), badge)

  const [dir] = recordings(root)
  const meta = readMeta(dir)
  const tr = meta.transcription || {}
  check('metadata.json says done', tr.status === 'done', JSON.stringify(tr))
  check('both languages are recorded', ['ru', 'en'].every((l) => (tr.languages || []).includes(l)), JSON.stringify(tr.languages))
  info(`model ${tr.model} on ${tr.device} (${tr.backend}) in ${tr.elapsedSec} s`)
  const txt = fs.readFileSync(path.join(dir, 'transcript.txt'), 'utf8')
  const json = JSON.parse(fs.readFileSync(path.join(dir, 'transcript.json'), 'utf8'))
  fs.mkdirSync(out, { recursive: true })
  fs.copyFileSync(path.join(dir, 'transcript.txt'), path.join(out, 'transcript.txt'))
  check('the Russian part is in Cyrillic', /таинствен/i.test(txt), txt.slice(0, 300))
  check('the English part is in Latin', /Holmes/.test(txt), txt.slice(-300))
  check('lines have timestamps', /^\[\d\d:\d\d:\d\d\] /m.test(txt))
  const langs = new Set(json.sentences.map((s) => s.lang))
  check('sentences carry their language', langs.has('ru') && langs.has('en'), [...langs].join(', '))
  check('one system track, its speaker named', json.tracks.length === 1 && json.tracks[0].speaker === 'Собеседники', JSON.stringify(json.tracks))
  check('the work files are gone', !['.transcribing.lock', '.transcript.partial.jsonl'].some((f) => fs.existsSync(path.join(dir, f))))
  check('the transcriber log is kept', fs.existsSync(path.join(dir, '.transcriber.log')))

  // «Заново» starts a fresh run; cancelling it stops the transcriber and keeps the old text.
  await app.click('tab-recordings')
  await app.menu(meta.id, 'transcribe')
  check('a fresh run starts', await app.until('a running row', `${ROW('running')} || ${ROW('queued')}`, 5000))
  await app.click('cancel-transcription')
  check('the run is cancelled', await app.until('a cancelled row', ROW('cancelled'), 15000), JSON.stringify(await app.recent()))
  await sleep(500)
  check('no transcriber is left running', spawnSync('pgrep', ['-f', `${transcriber} run`], { stdio: 'ignore' }).status !== 0)
  check('metadata.json says cancelled', readMeta(dir).transcription?.status === 'cancelled')
  check('the old transcript stays', fs.readFileSync(path.join(dir, 'transcript.txt'), 'utf8') === txt)
  check('the lock is released', !fs.existsSync(path.join(dir, '.transcribing.lock')))
  app.shot(out, '4-cancelled')
  const errors = await app.errors()
  check('no page errors', errors.length === 0, JSON.stringify(errors))

  // The state survives a restart, and a cancelled job is not picked up again.
  await app.quit()
  app = await lab.launch()
  await app.until('the list', "document.querySelector('[data-testid=recent-item]')", 5000)
  await sleep(1000)
  check('still cancelled after a restart', await app.run(`return ${ROW('cancelled')}`), JSON.stringify(await app.recent()))
  check('the queue stays empty', /нет задач/.test(await app.text('transcription')), await app.text('transcription'))
  quiet.kill()
} catch (error) {
  failed(error)
} finally {
  await lab.close()
  sink.unload()
}
finish()
