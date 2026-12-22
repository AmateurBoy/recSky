// Deleting audio (one recording, all with a finished text) and whole recordings, in a made-up library; the tabs, the
// palette after a restart and the window's own close button while recording.
// Usage: node app/e2e/delete.mjs [out-dir]
import fs from 'node:fs'
import path from 'node:path'
import { Lab, NullSink, check, failed, finish, preflight, readMeta, sleep } from './lib/harness.mjs'

const out = path.resolve(process.argv[2] || 'e2e-out/delete')
const DIALOG = "document.querySelector('[data-testid=confirm-delete]')"
const SIZE = 300_000

/** A finished recording with two tracks; `text` adds a transcript, `tr` is its transcription status. */
function fake(root, id, { text = true, tr = 'done' } = {}) {
  const dir = path.join(root, id)
  fs.mkdirSync(dir, { recursive: true })
  const track = (kind, file) => {
    fs.writeFileSync(path.join(dir, file), Buffer.alloc(SIZE))
    return {
      kind, file, source: null, device: 'test', rate: 48000, channels: 1, frames: 48000, durationSec: 754,
      firstSampleSec: 0, paddedFrames: 0, clippedChunks: 0, error: null,
    }
  }
  const [y, m, d, time] = id.split('/')
  const at = `${y}-${m}-${d}T${time.replaceAll('-', ':')}+02:00`
  const meta = {
    version: 1, id, title: null, status: 'completed', startedAt: at, endedAt: at, durationSec: 754,
    tracks: [track('system', 'system-audio.wav'), track('microphone', 'microphone.wav')],
    events: [], app: { name: 'recSky', version: '0.1.0' },
  }
  if (tr) {
    meta.transcription = {
      status: tr, updatedAt: at, language: 'auto', model: 'small', backend: 'cpu', device: 'CPU', languages: ['ru', 'en'], error: null, elapsedSec: 5,
    }
  }
  fs.writeFileSync(path.join(dir, 'metadata.json'), JSON.stringify(meta))
  if (text) {
    fs.writeFileSync(path.join(dir, 'transcript.txt'), '[00:00:01] Я: привет\n')
    fs.writeFileSync(path.join(dir, 'transcript.json'), '{}')
  }
  return dir
}
const wavs = (dir) => fs.readdirSync(dir).filter((f) => f.endsWith('.wav')).length

preflight()
const lab = new Lab('delete')
const sink = new NullSink('delete')
try {
  const root = lab.file('rec')
  const A = '2026/12/08/10-00-00'
  const B = '2026/12/08/11-00-00'
  const C = '2026/12/09/09-30-00'
  const NO_TEXT = '2026/12/10/12-00-00'
  const CANCELLED = '2026/12/10/13-00-00'
  const BROKEN = '2026/11/01/08-00-00'
  const [a, b, c] = [A, B, C].map((id) => fake(root, id))
  const noText = fake(root, NO_TEXT, { text: false, tr: null })
  const cancelled = fake(root, CANCELLED, { tr: 'cancelled' })
  const broken = fake(root, BROKEN)
  fs.writeFileSync(path.join(broken, 'metadata.json'), '{')
  lab.settings({ root, system: true, microphone: false, sink: sink.name, mic: null, transcription: { auto: false } })

  let app = await lab.launch()
  const visible = () => app.run("return [...document.querySelectorAll('main')].map((m) => !m.hidden)")
  check('«Запись» opens first', String(await visible()) === 'true,false,false')
  await app.click('tab-recordings')
  check('«Записи» shows the list', String(await visible()) === 'false,true,false')
  check('all recordings are listed', (await app.recent()).length === 6)
  const total = await app.text('audio-total')
  check('the audio size is summed up', total.includes('6 записей') && total.includes('2.9 МБ'), total)
  app.shot(out, '1-list')

  const items = (id) => app.run(`return [...document.querySelectorAll('[data-testid=recent-item][data-id="${id}"] .menu [data-testid]')].map((el) => el.dataset.testid)`)
  await app.menu(NO_TEXT)
  check('without a text only the whole recording can be deleted', String(await items(NO_TEXT)) === 'delete-recording', String(await items(NO_TEXT)))
  await app.menu(A)
  check('another menu closes the first', (await app.run("return document.querySelectorAll('.menu').length")) === 1)
  check('with a text there are all the items', String(await items(A)) === 'transcribe,delete-audio,delete-recording', String(await items(A)))
  app.shot(out, '2-menu')
  await app.run("document.querySelector('h1').click()")
  check('a click elsewhere closes the menu', await app.until('no menu', "!document.querySelector('.menu')", 3000))

  // One recording: «Отмена» keeps everything, the confirmation deletes the WAVs only.
  await app.menu(A, 'delete-audio')
  check('it asks first', await app.until('the question', DIALOG, 3000))
  check('the question names the size', (await app.text('confirm-delete')).includes('586 КБ'), await app.text('confirm-delete'))
  check('«Отмена» has the focus', await app.run("return document.activeElement.dataset.testid === 'delete-cancel'"))
  app.shot(out, '3-ask-audio')
  await app.click('delete-cancel')
  check('«Отмена» deletes nothing', (await app.until('no question', `!${DIALOG}`, 3000)) && wavs(a) === 2)
  await app.menu(A, 'delete-audio')
  await app.until('the question', DIALOG, 3000)
  await app.click('delete-confirm')
  check('the row says the audio is gone', await app.until('the mark', `document.querySelector('[data-id="${A}"]').textContent.includes('аудио удалено')`, 5000))
  check('the WAVs are gone, the texts stay', fs.readdirSync(a).sort().join() === 'metadata.json,transcript.json,transcript.txt', fs.readdirSync(a).join())
  check('metadata.json says when', Boolean(readMeta(a).audioDeletedAt) && readMeta(a).transcription.status === 'done')
  check('the other recordings are whole', [b, c, noText, cancelled, broken].every((dir) => wavs(dir) === 2))
  await app.menu(A)
  check('nothing is left to transcribe or to free', String(await items(A)) === 'delete-recording', String(await items(A)))

  // All with a finished text: not the one without a text, not the one whose new run was cancelled.
  await app.click('delete-audio-all')
  await app.until('the question', DIALOG, 3000)
  check('the question counts them', (await app.text('confirm-delete')).includes('2 записи'), await app.text('confirm-delete'))
  app.shot(out, '4-ask-all')
  await app.click('delete-confirm')
  check('no finished audio is left', await app.until('no bulk button', "!document.querySelector('[data-testid=delete-audio-all]')", 5000))
  check('both lost their WAVs', wavs(b) === 0 && wavs(c) === 0)
  check('the unfinished ones kept theirs', [noText, cancelled, broken].every((dir) => wavs(dir) === 2))
  check('the window says how much it freed', (await app.text('notice'))?.includes('1.1 МБ'), await app.text('notice'))

  // Whole recordings: one with a neighbour, one whose metadata does not read, alone in its month.
  await app.menu(B, 'delete-recording')
  await app.until('the question', DIALOG, 3000)
  check('the question says all of it goes', /вся папка/.test(await app.text('confirm-delete')))
  app.shot(out, '5-ask-recording')
  await app.click('delete-cancel')
  await sleep(300)
  check('«Отмена» keeps the recording', fs.existsSync(b))
  await app.menu(B, 'delete-recording')
  await app.until('the question', DIALOG, 3000)
  await app.click('delete-confirm')
  check('the row is gone', await app.until('five rows', "document.querySelectorAll('[data-testid=recent-item]').length === 5", 5000))
  check('its folder is gone, the neighbour stays', !fs.existsSync(b) && fs.existsSync(a))
  await app.menu(BROKEN, 'delete-recording')
  await app.until('the question', DIALOG, 3000)
  await app.click('delete-confirm')
  await app.until('four rows', "document.querySelectorAll('[data-testid=recent-item]').length === 4", 5000)
  check('an unreadable one goes with its empty month', !fs.existsSync(path.join(root, '2026/11')) && fs.existsSync(path.join(root, '2026/12')))
  app.shot(out, '6-after')

  // Rust refuses what the window does not offer.
  const refused = await app.wd('POST', '/execute/async', {
    script: `const done = arguments[arguments.length - 1];
      const { invoke } = window.__TAURI_INTERNALS__;
      Promise.all([
        invoke('delete_audio', { dirs: [arguments[0]] }).then((r) => r.errors.length === 1),
        invoke('delete_recording', { dir: arguments[1] }).then(() => false, () => true),
        invoke('delete_recording', { dir: '/tmp' }).then(() => false, () => true),
      ]).then(done, (e) => done(String(e)))`,
    args: [noText, root],
  })
  check('no text, the root and outside folders are refused', String(refused) === 'true,true,true', String(refused))
  check('and nothing is gone', wavs(noText) === 2 && fs.existsSync(root))

  // ⚙ and the palettes.
  await app.click('settings-open')
  check('⚙ opens the settings', String(await visible()) === 'false,false,true')
  await app.click('palette-ocean')
  await app.run(`const s = document.querySelector('[data-testid=theme-mode]'); s.value = 'dark'; s.dispatchEvent(new Event('change', { bubbles: true }))`)
  const BG = "getComputedStyle(document.body).backgroundColor === 'rgb(15, 27, 38)'"
  check('the palette shows at once', await app.until('the ocean', BG, 3000))
  await sleep(300)
  app.shot(out, '7-settings-ocean')
  check('the theme is saved', JSON.stringify(lab.readSettings().theme) === '{"mode":"dark","palette":"ocean"}', JSON.stringify(lab.readSettings().theme))
  // The narrowest window, light and dark: nothing sticks out sideways.
  const pick = (mode) => app.run(`const s = document.querySelector('[data-testid=theme-mode]'); s.value = '${mode}'; s.dispatchEvent(new Event('change', { bubbles: true }))`)
  await app.click('palette-default')
  await app.run("window.__TAURI_INTERNALS__.invoke('window_set_size', { width: 100, height: 100 })")
  check('the window shrinks to its minimum', await app.until('420×560', 'innerWidth === 420 && innerHeight === 560', 3000), await app.run('return `${innerWidth}×${innerHeight}`'))
  for (const mode of ['light', 'dark']) {
    await app.click('settings-open')
    if (!String(await visible()).endsWith('true')) await app.click('settings-open')
    await pick(mode)
    for (const [tab, name] of [['settings-open', 'settings'], ['tab-recordings', 'recordings'], ['tab-record', 'record']]) {
      if (tab !== 'settings-open') await app.click(tab)
      await sleep(250)
      const wide = await app.run(`const box = document.querySelector('main:not([hidden])').getBoundingClientRect();
        return [...document.querySelectorAll('header *, main:not([hidden]) *')].filter((el) => el.getBoundingClientRect().right > box.right + 0.5 && !el.closest('.ellipsis')).map((el) => el.className || el.tagName)`)
      check(`«${name}» fits at 420 px, ${mode}`, wide.length === 0, wide.join(', '))
      app.shot(out, `8-narrow-${mode}-${name}`)
    }
  }
  await app.click('settings-open')
  await app.click('palette-ocean')
  await sleep(300)
  const errors = await app.errors()
  check('no page errors', errors.length === 0, JSON.stringify(errors))

  await app.quit()
  app = await lab.launch()
  check('the palette survives a restart', await app.until('the ocean', BG, 3000))
  check('so does the list', (await app.recent()).filter((r) => r.text.includes('аудио удалено')).length === 2, JSON.stringify(await app.recent()))

  // The recording in progress offers no deletion; the window's own ✕ asks first.
  await app.click('start')
  await app.until('recording', "document.querySelector('[data-testid=phase]').dataset.phase === 'recording'", 15000)
  await app.click('tab-recordings')
  const live = await app.run("return document.querySelector('[data-testid=recent-item][data-status=recording]').dataset.id")
  await app.menu(live)
  check('a live recording cannot be deleted', (await items(live)).length === 0, String(await items(live)))
  await app.click('window-close')
  check('✕ while recording asks', await app.until('the question', "document.querySelector('[data-testid=confirm-quit]')", 5000))
  await app.click('quit-confirm')
  check('and quits after the answer', await app.waitExit(20000))
  await app.dropSession()
  check('the recording is saved', readMeta(path.join(root, live)).status === 'completed')
} catch (error) {
  failed(error)
} finally {
  await lab.close()
  sink.unload()
}
finish()
