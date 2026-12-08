// kill -9 while recording: the next start repairs the files, marks the recording recovered and says so.
// Usage: node app/e2e/crash.mjs [out-dir]
import path from 'node:path'
import { Lab, NullSink, SINK_WARMUP, check, failed, finish, playTone, power, preflight, readMeta, readWav, recordings, sleep } from './lib/harness.mjs'

const out = path.resolve(process.argv[2] || 'e2e-out/crash')

preflight()
const lab = new Lab('crash')
const sink = new NullSink('crash')
try {
  const root = lab.file('rec')
  lab.settings({ root, system: true, microphone: false, sink: sink.name, mic: null, transcription: { auto: false } })
  const tone = playTone(sink.name, 440, 60)
  await sleep(SINK_WARMUP)

  let app = await lab.launch()
  await app.click('start')
  check('recording starts', await app.until('recording', "document.querySelector('[data-testid=phase]').dataset.phase === 'recording'", 15000))
  await sleep(5000) // past two 2 s syncs
  process.kill(app.pid, 'SIGKILL')
  check('kill -9 ends the app', await app.waitExit(10000))
  await app.dropSession()
  const dirs = recordings(root)
  check('the folder is left as recording', dirs.length === 1 && readMeta(dirs[0]).status === 'recording')

  app = await lab.launch()
  check('the window says it recovered a recording', await app.until('the banner', "document.querySelector('[data-testid=recovered]')", 10000))
  const banner = await app.text('recovered')
  check('the banner names the folder', banner.includes(dirs[0]), banner)
  check('listed as recovered', await app.until('a recovered row', "[...document.querySelectorAll('[data-testid=recent-item]')].some((li) => li.dataset.status === 'recovered')", 5000))
  app.shot(out, '1-recovered')
  const meta = readMeta(dirs[0])
  check('metadata.json says recovered', meta.status === 'recovered', meta.status)
  check('a recovered event is logged', meta.events.some((e) => e.kind === 'recovered'))
  const wav = readWav(path.join(dirs[0], 'system-audio.wav'))
  check('the WAV is valid again', wav.dataBytes === wav.fileDataBytes && wav.frames > 0)
  check('at most ≈2 s are lost', wav.seconds > 2.5, `${wav.seconds.toFixed(2)} s kept of ≈5`)
  const end = wav.ch0.subarray(Math.max(0, wav.ch0.length - 48000))
  check('the tone survived', power(end, 440) > 100 * Math.max(power(end, 1000), 1e-12))
  tone.kill()
} catch (error) {
  failed(error)
} finally {
  await lab.close()
  sink.unload()
}
finish()
