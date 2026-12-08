// Ending the app while recording: the close button asks first and both answers work; SIGTERM finishes the files.
// Usage: node app/e2e/quit.mjs [out-dir]
import path from 'node:path'
import { Lab, NullSink, SINK_WARMUP, check, failed, finish, playTone, preflight, readMeta, readWav, recordings, sleep } from './lib/harness.mjs'

const out = path.resolve(process.argv[2] || 'e2e-out/quit')
const PHASE = (p) => `document.querySelector('[data-testid=phase]').dataset.phase === '${p}'`
const CONFIRM = "document.querySelector('[data-testid=confirm-quit]')"

preflight()
const lab = new Lab('quit')
const sink = new NullSink('quit')
try {
  const root = lab.file('rec')
  lab.settings({ root, system: true, microphone: false, sink: sink.name, mic: null, transcription: { auto: false } })
  const tone = playTone(sink.name, 440, 120)
  await sleep(SINK_WARMUP)

  // An idle window closes at once.
  let app = await lab.launch()
  app.requestClose()
  check('an idle window closes without asking', await app.waitExit(10000))
  await app.dropSession()

  // The close button while recording asks; «Продолжить запись» keeps recording, «Остановить и выйти» saves and quits.
  app = await lab.launch()
  await app.click('start')
  check('recording starts', await app.until('recording', PHASE('recording'), 15000))
  await sleep(2500)
  app.requestClose()
  check('closing while recording asks first', await app.until('the question', CONFIRM, 5000))
  check('the app keeps running while it asks', app.alive() && (await app.phase()) === 'recording')
  app.shot(out, '1-confirm')
  await app.click('quit-cancel')
  await sleep(1500)
  check('«Продолжить запись» keeps recording', !(await app.run(`return Boolean(${CONFIRM})`)) && (await app.phase()) === 'recording' && app.alive())
  app.requestClose()
  check('asks again', await app.until('the question', CONFIRM, 5000))
  await app.click('quit-confirm')
  check('«Остановить и выйти» quits', await app.waitExit(20000))
  await app.dropSession()
  let dirs = recordings(root)
  let meta = dirs.length === 1 ? readMeta(dirs[0]) : null
  check('the recording is completed', meta?.status === 'completed', meta?.status)
  const wav = readWav(path.join(dirs[0], 'system-audio.wav'))
  check('it holds the whole time', wav.seconds > 3.5 && wav.dataBytes === wav.fileDataBytes, `${wav.seconds.toFixed(2)} s`)

  // SIGTERM (logout, kill) while recording finishes the files too.
  app = await lab.launch()
  await app.click('start')
  check('recording starts again', await app.until('recording', PHASE('recording'), 15000))
  await sleep(2500)
  process.kill(app.pid, 'SIGTERM')
  check('SIGTERM quits', await app.waitExit(20000))
  await app.dropSession()
  dirs = recordings(root)
  meta = dirs.length === 2 ? readMeta(dirs[1]) : null
  check('the SIGTERM recording is completed', meta?.status === 'completed', meta?.status)
  check('its length is right', meta && meta.durationSec > 2 && meta.durationSec < 8, meta?.durationSec)
  tone.kill()
} catch (error) {
  failed(error)
} finally {
  await lab.close()
  sink.unload()
}
finish()
