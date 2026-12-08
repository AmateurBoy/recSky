// Folder picker, a recording of system audio only (a tone on a null sink), and the list after a restart.
// Usage: node app/e2e/record.mjs [out-dir]
import fs from 'node:fs'
import path from 'node:path'
import {
  Lab, NullSink, RATE, SINK_WARMUP, check, failed, finish, playTone, power, preflight, readMeta, readWav, recordings, sleep,
} from './lib/harness.mjs'

const out = path.resolve(process.argv[2] || 'e2e-out/record')
const PHASE = (p) => `document.querySelector('[data-testid=phase]').dataset.phase === '${p}'`

preflight()
const lab = new Lab('record')
const sink = new NullSink('record')
try {
  const first = lab.file('first')
  const picked = lab.file('picked')
  fs.mkdirSync(picked)
  lab.settings({ root: first, system: true, microphone: false, sink: sink.name, mic: null, transcription: { auto: false } })
  const tone = playTone(sink.name, 440, 60)
  await sleep(SINK_WARMUP)

  let app = await lab.launch()
  const server = await app.text('server')
  check('the sound server is named', /PulseAudio|PipeWire/.test(server), server)
  check('the chosen output is selected', (await app.value('device-system')) === sink.name)
  check('the microphone is off', (await app.run("return document.querySelector('[data-testid=toggle-microphone]').checked")) === false)
  check('the folder from the settings shows', (await app.text('root')) === first)
  check('transcription status is shown', (await app.text('transcription')).includes('Транскрибация'))
  app.shot(out, '1-idle')

  // The standard folder picker (GTK) chooses where recordings go.
  await app.click('pick-folder')
  await app.pickFolder('Папка для записей', picked)
  check('the picked folder shows', await app.until('the new root', "document.querySelector('[data-testid=root]').textContent === arguments[0]", 10000, picked))
  check('the picked folder is saved', lab.readSettings().root === picked)

  await app.click('start')
  check('recording starts', await app.until('recording', PHASE('recording'), 15000))
  await sleep(4000)
  const timer = await app.text('timer')
  check('the timer runs', timer >= '00:00:03', timer)
  const peak = Number(await app.attr('meter-system', 'data-peak'))
  check('the system meter shows the tone', peak > -20 && peak < 0, `${peak} dBFS`)
  check('the microphone meter stays empty', (await app.attr('meter-microphone', 'data-peak')) === '')
  check('the device being recorded is named', (await app.text('live-device-system'))?.includes('recSky-e2e-record'), await app.text('live-device-system'))
  check('the controls are locked', await app.run("return document.querySelector('[data-testid=toggle-system]').disabled && document.querySelector('[data-testid=pick-folder]').disabled"))
  const live = await app.recent()
  check('the live recording is listed', live.length === 1 && live[0].text.includes('Идёт запись'), JSON.stringify(live))
  app.shot(out, '2-recording')

  await app.click('stop')
  check('recording stops', await app.until('idle', PHASE('idle'), 15000))
  check('listed as completed', await app.until('a completed row', "[...document.querySelectorAll('[data-testid=recent-item]')].some((li) => li.dataset.status === 'completed')", 5000))
  app.shot(out, '3-stopped')

  const dirs = recordings(picked)
  check('one recording, in the picked folder', dirs.length === 1 && recordings(first).length === 0, dirs.join(', '))
  const meta = readMeta(dirs[0])
  check('metadata.json says completed', meta.status === 'completed', meta.status)
  check('only the system track', meta.tracks.length === 1 && meta.tracks[0].file === 'system-audio.wav' && !fs.existsSync(path.join(dirs[0], 'microphone.wav')))
  check('the track recorded the chosen output', meta.tracks[0].device === `${sink.name}.monitor`, meta.tracks[0].device)
  const wav = readWav(path.join(dirs[0], 'system-audio.wav'))
  check('stereo 48 kHz', wav.rate === RATE && wav.channels === 2)
  check('the length matches the recording', wav.seconds > 3.5 && wav.seconds < 8, `${wav.seconds.toFixed(2)} s`)
  check('the header matches the data', wav.dataBytes === wav.fileDataBytes)
  const last = wav.ch0.subarray(wav.ch0.length - RATE)
  const ratio = power(last, 440) / Math.max(power(last, 1000), 1e-12)
  check('the tone is in the file', ratio > 100, `440 Hz / 1 kHz power ${ratio.toExponential(1)}`)
  const errors = await app.errors()
  check('no page errors', errors.length === 0, JSON.stringify(errors))

  // Criterion 12 of the spec: recordings come back after a restart.
  await app.quit()
  app = await lab.launch()
  await app.until('the list', "document.querySelector('[data-testid=recent-item]')", 5000)
  const after = await app.recent()
  check('listed after a restart', after.length === 1 && after[0].status === 'completed', JSON.stringify(after))
  check('the folder choice survives a restart', (await app.text('root')) === picked)
  tone.kill()
} catch (error) {
  failed(error)
} finally {
  await lab.close()
  sink.unload()
}
finish()
