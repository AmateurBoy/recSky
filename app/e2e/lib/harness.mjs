// End-to-end harness for recSky: the real window under tauri-driver + WebKitWebDriver in a nested X server (Xephyr,
// no window manager), so the window and its folder dialog never reach the desktop. Adapted from Lotsman's e2e harness.
// Each Lab has its own temp root with XDG_CONFIG_HOME, HOME and recordings folders. Sound goes through throw-away
// null sinks with pacat tones, as in bins/rec/tests/pulse.rs: no real device is recorded.
// Needs: Xephyr, xdotool, xdpyinfo, ImageMagick `import`, WebKitWebDriver (webkit2gtk-driver), tauri-driver
// (cargo install tauri-driver --locked), pactl and pacat, and the app built with the page inside:
//   (cd app && npm run build) && cargo build -p recsky-app --features tauri/custom-protocol
// or RECSKY_APP=<binary or AppImage>.
// run.mjs starts each suite on a D-Bus session, display and driver port of its own (RECSKY_E2E_OWN_BUS): the app is
// single-instance per bus, so suites run side by side and next to the user's own recSky, which they never touch.
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

export const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..')
export const APP = path.resolve(process.env.RECSKY_APP || path.join(REPO, 'target/debug/recsky'))
const NUM = process.env.DISPLAY_NUM || '99'
const DISPLAY = `:${NUM}`
const WD_PORT = Number(process.env.WD_PORT || 4444)
const DRIVER = process.env.TAURI_DRIVER || [path.join(os.homedir(), '.cargo/bin/tauri-driver'), 'tauri-driver'].find((p) => !p.includes('/') || fs.existsSync(p))
export const RATE = 48000
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

// ---------- results ----------
let ok = 0
let bad = 0
export const check = (name, cond, extra = '') => {
  cond ? ok++ : bad++
  console.log(`${cond ? 'PASS' : 'FAIL'} ${name}${extra !== '' ? ` — ${extra}` : ''}`)
  return cond
}
/** A note in the log that is not a check. */
export const info = (message) => console.log(`INFO ${message}`)
export const failed = (error) => {
  bad++
  console.log(`FAIL exception — ${(error && error.stack) || error}`)
}
export function finish() {
  console.log(`\n${ok} passed, ${bad} failed`)
  process.exit(bad ? 1 : 0)
}

// ---------- environment ----------
// A snap-packaged editor leaks its GTK/GIO paths; the desktop's input method serves the real display, not Xephyr.
function cleanEnv() {
  const env = { ...process.env }
  for (const key of Object.keys(env)) {
    if (/^SNAP/.test(key) || ['GDK_PIXBUF_MODULEDIR', 'GDK_PIXBUF_MODULE_FILE', 'GIO_MODULE_DIR', 'GSETTINGS_SCHEMA_DIR', 'GTK_EXE_PREFIX',
      'GTK_IM_MODULE_FILE', 'GTK_PATH', 'LOCPATH', 'GIO_LAUNCHED_DESKTOP_FILE', 'GIO_LAUNCHED_DESKTOP_FILE_PID', 'WAYLAND_DISPLAY',
      'XDG_DATA_HOME', 'GTK_IM_MODULE', 'QT_IM_MODULE', 'XMODIFIERS', 'RECSKY_ROOT'].includes(key)) delete env[key]
  }
  env.XDG_DATA_DIRS = (env.XDG_DATA_DIRS || '/usr/local/share:/usr/share').split(':').filter((p) => !p.includes('/snap/')).join(':')
  return env
}

const displayUp = () => spawnSync('xdpyinfo', ['-display', DISPLAY], { stdio: 'ignore' }).status === 0
let xephyr = null
async function ensureDisplay() {
  if (displayUp()) return
  const lock = `/tmp/.X${NUM}-lock`
  if (fs.existsSync(lock)) {
    try { process.kill(Number(fs.readFileSync(lock, 'utf8').trim()), 0) } catch { fs.rmSync(lock, { force: true }) }
  }
  xephyr = spawn('Xephyr', [DISPLAY, '-screen', '1100x900', '-ac', '-nolisten', 'tcp'], { stdio: 'ignore', detached: true, env: cleanEnv() })
  for (let i = 0; i < 100 && !displayUp(); i++) await sleep(100)
  if (!displayUp()) throw new Error('Xephyr did not start')
}

const cleanups = []
export const onExit = (f) => cleanups.push(f)
process.on('exit', () => {
  for (const f of cleanups.reverse()) try { f() } catch {}
  if (xephyr && xephyr.exitCode === null) try { process.kill(-xephyr.pid, 'SIGTERM') } catch {}
})

export function preflight() {
  const missing = []
  for (const tool of ['Xephyr', 'xdotool', 'xdpyinfo', 'import', 'WebKitWebDriver', 'pactl', 'pacat', 'paplay', 'python3']) {
    if (spawnSync('sh', ['-c', `command -v ${tool}`], { stdio: 'ignore' }).status !== 0) missing.push(tool)
  }
  if (!fs.existsSync(APP)) missing.push(`the app (${APP}: see the head of app/e2e/lib/harness.mjs)`)
  if (spawnSync('sh', ['-c', `command -v ${DRIVER}`], { stdio: 'ignore' }).status !== 0) missing.push('tauri-driver (cargo install tauri-driver --locked)')
  if (missing.length) throw new Error(`missing: ${missing.join(', ')}`)
  if (spawnSync('pactl', ['info'], { stdio: 'ignore' }).status !== 0) throw new Error('no sound server (pactl info failed)')
  // Another recSky would take over the start (single instance), another driver holds the port.
  if (process.env.RECSKY_E2E_OWN_BUS) return
  if (spawnSync('pgrep', ['-x', 'recsky'], { stdio: 'ignore' }).status === 0) throw new Error('a recSky is running: quit it first')
  if (spawnSync('pgrep', ['-x', 'tauri-driver'], { stdio: 'ignore' }).status === 0) throw new Error('another tauri-driver runs: stop it first')
}

// ---------- sound ----------
/** A throw-away null sink; unloaded on close and at exit. */
export class NullSink {
  constructor(tag) {
    this.name = `recsky_e2e_${tag}_${process.pid}`
    this.module = execFileSync('pactl', ['load-module', 'module-null-sink', `sink_name=${this.name}`,
      `sink_properties=device.description=recSky-e2e-${tag}`], { encoding: 'utf8' }).trim()
    onExit(() => this.unload())
  }
  unload() {
    if (this.module) spawnSync('pactl', ['unload-module', this.module], { stdio: 'ignore' })
    this.module = null
  }
}

/** Plays a stereo sine into `sink` through pacat, like bins/rec/tests/pulse.rs. Returns the child; kill() stops it. */
export function playTone(sink, freq, secs, amp = 0.5) {
  const child = spawn('pacat', ['--playback', `--device=${sink}`, '--client-name=recsky-e2e', '--stream-name=recsky-e2e-tone',
    '--format=s16le', `--rate=${RATE}`, '--channels=2', '--raw', '--latency-msec=50'], { stdio: ['pipe', 'ignore', 'ignore'] })
  const frames = Math.floor(secs * RATE)
  const buf = Buffer.alloc(frames * 4)
  for (let i = 0; i < frames; i++) {
    const v = Math.round(amp * 32767 * Math.sin((2 * Math.PI * freq * i) / RATE))
    buf.writeInt16LE(v, i * 4)
    buf.writeInt16LE(v, i * 4 + 2)
  }
  child.stdin.on('error', () => {})
  child.stdin.end(buf)
  onExit(() => child.kill())
  return child
}

/** Plays a WAV file into `sink` through paplay. Resolves when the file has played. */
export function playFile(sink, file) {
  return new Promise((resolve, reject) => {
    const child = spawn('paplay', [`--device=${sink}`, '--client-name=recsky-e2e', '--stream-name=recsky-e2e-file', file], { stdio: 'ignore' })
    onExit(() => child.kill())
    child.on('error', reject)
    child.on('exit', (code) => (code === 0 ? resolve() : reject(new Error(`paplay exited with ${code}`))))
  })
}

/** A fresh null sink sleeps ≈2 s on its initial timer before it renders at low latency. */
export const SINK_WARMUP = 2300

// ---------- WAV ----------
/** Format and channel-0 samples of a WAV/RF64 file; `dataBytes` is what the header claims. */
export function readWav(file) {
  const b = fs.readFileSync(file)
  const riff = b.toString('ascii', 0, 4)
  if (riff !== 'RIFF' && riff !== 'RF64') throw new Error(`${file}: not a WAV (${riff})`)
  let pos = 12
  let fmt = null
  let ds64 = null
  while (pos + 8 <= b.length) {
    const id = b.toString('ascii', pos, pos + 4)
    let size = b.readUInt32LE(pos + 4)
    if (id === 'ds64') ds64 = Number(b.readBigUInt64LE(pos + 16))
    if (id === 'fmt ') fmt = { channels: b.readUInt16LE(pos + 10), rate: b.readUInt32LE(pos + 12), bits: b.readUInt16LE(pos + 22) }
    if (id === 'data') {
      if (size === 0xffffffff && ds64 !== null) size = ds64
      const start = pos + 8
      const frameBytes = fmt.channels * 2
      const frames = Math.floor(size / frameBytes)
      const ch0 = new Float64Array(frames)
      for (let i = 0; i < frames; i++) ch0[i] = b.readInt16LE(start + i * frameBytes) / 32768
      return { ...fmt, dataBytes: size, fileDataBytes: b.length - start, frames, seconds: frames / fmt.rate, ch0 }
    }
    pos += 8 + size + (size % 2)
  }
  throw new Error(`${file}: no data chunk`)
}

/** Goertzel power of `freq` in `x` (normalised by length). */
export function power(x, freq, rate = RATE) {
  const k = (2 * Math.cos((2 * Math.PI * freq) / rate))
  let s1 = 0
  let s2 = 0
  for (const v of x) {
    const s = v + k * s1 - s2
    s2 = s1
    s1 = s
  }
  return (s1 * s1 + s2 * s2 - k * s1 * s2) / (x.length * x.length)
}

/** Recording folders (with metadata.json) under `root`, oldest first. */
export function recordings(root) {
  const out = []
  const walk = (dir, depth) => {
    if (fs.existsSync(path.join(dir, 'metadata.json'))) return out.push(dir)
    if (depth >= 4 || !fs.existsSync(dir)) return
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) if (e.isDirectory()) walk(path.join(dir, e.name), depth + 1)
  }
  walk(root, 0)
  return out.sort()
}

export const readMeta = (dir) => JSON.parse(fs.readFileSync(path.join(dir, 'metadata.json'), 'utf8'))

// ---------- the lab ----------
export class Lab {
  constructor(name) {
    this.name = name
    this.root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), `recsky-e2e-${name}-`)))
    this.cfg = path.join(this.root, 'cfg')
    this.home = path.join(this.root, 'home')
    for (const dir of [path.join(this.cfg, 'recsky'), this.home]) fs.mkdirSync(dir, { recursive: true, mode: 0o700 })
    this.driver = null
    this.app = null
  }

  file(rel) {
    return path.join(this.root, rel)
  }

  settings(value) {
    fs.writeFileSync(path.join(this.cfg, 'recsky', 'settings.json'), JSON.stringify(value, null, 2))
  }

  readSettings() {
    return JSON.parse(fs.readFileSync(path.join(this.cfg, 'recsky', 'settings.json'), 'utf8'))
  }

  env() {
    const env = cleanEnv()
    // HOME moves into the lab: the PulseAudio cookie stays where the sound server expects it.
    const cookie = path.join(os.homedir(), '.config/pulse/cookie')
    return {
      ...env, DISPLAY, GDK_BACKEND: 'x11', HOME: this.home, XDG_CONFIG_HOME: this.cfg,
      ...(fs.existsSync(cookie) && !env.PULSE_COOKIE ? { PULSE_COOKIE: cookie } : {}),
    }
  }

  async startDriver() {
    if (this.driver) return
    await ensureDisplay()
    const log = fs.openSync(path.join(this.root, 'driver.log'), 'a')
    this.driver = spawn(DRIVER, ['--port', String(WD_PORT), '--native-port', String(WD_PORT + 1)], { env: this.env(), stdio: ['ignore', log, log], detached: true })
    onExit(() => { try { process.kill(-this.driver.pid, 'SIGTERM') } catch {} })
    for (let i = 0; i < 100; i++) {
      if (await fetch(`http://127.0.0.1:${WD_PORT}/status`).then(() => true, () => false)) return
      await sleep(100)
    }
    throw new Error(`tauri-driver did not start: ${fs.readFileSync(path.join(this.root, 'driver.log'), 'utf8')}`)
  }

  async launch() {
    await this.startDriver()
    this.app = await App.start(this)
    return this.app
  }

  async close() {
    if (this.app) await this.app.quit().catch(() => {})
    this.app = null
    if (this.driver) {
      try { process.kill(-this.driver.pid, 'SIGTERM') } catch {}
      this.driver = null
      await sleep(300)
    }
    spawnSync('pkill', ['-f', `WebKitWebDriver --port=${WD_PORT + 1}`], { stdio: 'ignore' })
    if (!process.env.E2E_KEEP) fs.rmSync(this.root, { recursive: true, force: true })
    else console.log(`INFO kept ${this.root}`)
  }
}

// ---------- the window ----------
const xdo = (...args) => execFileSync('xdotool', args, { encoding: 'utf8', env: { ...process.env, DISPLAY } }).trim()
const xdoOk = (...args) => spawnSync('xdotool', args, { encoding: 'utf8', env: { ...process.env, DISPLAY } })

// Sends WM_DELETE_WINDOW, what a window manager's close button does (Xephyr has no window manager to ask).
const CLOSE_REQUEST = `
import ctypes, sys
x = ctypes.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
x.XOpenDisplay.argtypes = [ctypes.c_char_p]
x.XInternAtom.restype = ctypes.c_ulong
x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
x.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
x.XFlush.argtypes = [ctypes.c_void_p]
class ClientMessage(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
                ("display", ctypes.c_void_p), ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
                ("format", ctypes.c_int), ("data", ctypes.c_long * 5)]
class Event(ctypes.Union):
    _fields_ = [("xclient", ClientMessage), ("pad", ctypes.c_long * 24)]
dpy = x.XOpenDisplay(sys.argv[1].encode())
win = int(sys.argv[2])
ev = Event()
ev.xclient.type = 33
ev.xclient.window = win
ev.xclient.message_type = x.XInternAtom(dpy, b"WM_PROTOCOLS", 0)
ev.xclient.format = 32
ev.xclient.data[0] = x.XInternAtom(dpy, b"WM_DELETE_WINDOW", 0)
x.XSendEvent(dpy, win, 0, 0, ctypes.byref(ev))
x.XFlush(dpy)
`

const WATCH_ERRORS = `if (!window.__e2eErrors) {
  window.__e2eErrors = [];
  addEventListener('error', (e) => window.__e2eErrors.push(String(e.message)));
  addEventListener('unhandledrejection', (e) => window.__e2eErrors.push(String(e.reason && (e.reason.stack || e.reason))));
  const original = console.error;
  console.error = (...args) => { window.__e2eErrors.push(args.map(String).join(' ')); original.apply(console, args); };
}`

export class App {
  static async start(lab) {
    const app = new App(lab)
    const session = await app.wd('POST', '/session', { capabilities: { alwaysMatch: { 'tauri:options': { application: APP } } } })
    app.session = session.sessionId
    const ready = await app.until('the main window', "document.readyState === 'complete' && document.querySelector('[data-testid=start]') && document.querySelector('[data-testid=root]').textContent !== '…'", 40000)
    if (!ready) throw new Error('the main window did not load')
    await app.run(WATCH_ERRORS)
    app.pid = app.findPid()
    return app
  }

  constructor(lab) {
    this.lab = lab
  }

  async wd(method, url, body) {
    const full = `http://127.0.0.1:${WD_PORT}${this.session && url !== '/session' ? `/session/${this.session}` : ''}${url}`
    const res = await fetch(full, { method, headers: { 'content-type': 'application/json' }, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(90000) })
    const json = await res.json().catch(() => ({}))
    if (json.value && json.value.error) throw new Error(`${method} ${url}: ${json.value.error}: ${json.value.message}`)
    return json.value
  }

  run(body, ...args) {
    return this.wd('POST', '/execute/sync', { script: body, args })
  }

  async until(what, expression, ms = 15000, ...args) {
    const end = Date.now() + ms
    while (Date.now() < end) {
      if (await this.run(`return Boolean(${expression})`, ...args).catch(() => false)) return true
      await sleep(150)
    }
    console.log(`INFO timed out waiting for ${what}`)
    return false
  }

  async click(testId) {
    const missing = await this.run(`const el = document.querySelector('[data-testid="' + arguments[0] + '"]');
      if (!el) return 'no ' + arguments[0]; if (el.disabled) return arguments[0] + ' is disabled'; el.click(); return ''`, testId)
    if (missing) throw new Error(`click: ${missing}`)
  }

  text(testId) {
    return this.run(`const el = document.querySelector('[data-testid="' + arguments[0] + '"]'); return el ? el.textContent : null`, testId)
  }

  attr(testId, name) {
    return this.run(`const el = document.querySelector('[data-testid="' + arguments[0] + '"]'); return el ? el.getAttribute(arguments[1]) : null`, testId, name)
  }

  value(testId) {
    return this.run(`const el = document.querySelector('[data-testid="' + arguments[0] + '"]'); return el ? el.value : null`, testId)
  }

  /** Opens the «⋯» menu of the row whose data-id is `id` and clicks an item of it; without `item` only opens it. */
  async menu(id, item) {
    const row = `document.querySelector('[data-testid=recent-item][data-id="${id}"]')`
    await this.run(`${row}.querySelector('[data-testid=row-menu]').click()`)
    if (!(await this.until('the row menu', `${row}.querySelector('.menu')`, 3000))) throw new Error(`no menu at ${id}`)
    if (item) await this.run(`${row}.querySelector('.menu [data-testid=${item}]').click()`)
  }

  exists(testId) {
    return this.run(`return Boolean(document.querySelector('[data-testid="' + arguments[0] + '"]'))`, testId)
  }

  phase() {
    return this.attr('phase', 'data-phase')
  }

  /** [{id, status, text}] of the «Последние записи» rows. */
  recent() {
    return this.run(`return [...document.querySelectorAll('[data-testid=recent-item]')].map((li) => ({ id: li.dataset.id, status: li.dataset.status, text: li.innerText }))`)
  }

  errors() {
    return this.run('return window.__e2eErrors || []')
  }

  findPid() {
    // Only the one on this lab's display: the user's recSky and the other suites' are not ours to signal.
    const ours = (pid) => {
      try { return fs.readFileSync(`/proc/${pid}/environ`, 'utf8').split('\0').includes(`XDG_CONFIG_HOME=${this.lab.cfg}`) } catch { return false }
    }
    const pids = (...args) => spawnSync('pgrep', args, { encoding: 'utf8' }).stdout.trim().split('\n').filter((pid) => pid && ours(pid))
    return Number(pids('-x', 'recsky').pop() || pids('-f', APP).pop()) || null
  }

  alive() {
    if (!this.pid) return false
    try { process.kill(this.pid, 0); return true } catch { return false }
  }

  async waitExit(ms = 20000) {
    const end = Date.now() + ms
    while (Date.now() < end && this.alive()) await sleep(100)
    return !this.alive()
  }

  windowId() {
    const found = xdoOk('search', '--onlyvisible', '--name', '^recSky$')
    return found.status === 0 ? found.stdout.trim().split('\n')[0] : null
  }

  /** The window manager's close button: WM_DELETE_WINDOW to the window. */
  requestClose() {
    const id = this.windowId()
    if (!id) throw new Error('no recSky window')
    execFileSync('python3', ['-I', '-c', CLOSE_REQUEST, DISPLAY, id])
  }

  /** The GTK folder dialog: types the folder into its location bar and picks it (as in Lotsman's e2e). */
  async pickFolder(title, folder) {
    const end = Date.now() + 15000
    let id = null
    while (Date.now() < end && !id) {
      const found = xdoOk('search', '--onlyvisible', '--name', title)
      if (found.status === 0) id = found.stdout.trim().split('\n')[0]
      else await sleep(200)
    }
    if (!id) throw new Error(`no dialog «${title}»`)
    xdo('windowfocus', '--sync', id)
    await sleep(500)
    xdo('key', 'ctrl+l')
    await sleep(300)
    xdo('type', '--delay', '15', `${folder.replace(/\/+$/, '')}/`)
    await sleep(400)
    xdo('key', 'Delete')
    await sleep(200)
    xdo('key', 'Return')
    const open = () => xdoOk('search', '--onlyvisible', '--name', title).status === 0
    await sleep(800)
    // The folder may still be loading: on a busy machine more than one Return is needed.
    for (let i = 0; i < 4 && open(); i++) {
      xdoOk('windowfocus', '--sync', id)
      xdoOk('key', 'ctrl+l')
      await sleep(300)
      xdoOk('key', 'Return')
      await sleep(700)
    }
    for (let i = 0; i < 50 && open(); i++) await sleep(100)
    if (open()) throw new Error(`the dialog «${title}» stayed open`)
  }

  /** An X capture of the window. */
  shot(out, name) {
    fs.mkdirSync(out, { recursive: true })
    spawnSync('import', ['-display', DISPLAY, '-window', this.windowId() || 'root', path.join(out, `${name}.png`)], { stdio: 'ignore' })
  }

  /** SIGTERM, like a logout: the app finishes any recording and quits. */
  async quit() {
    const pid = this.pid || this.findPid()
    if (pid) {
      try { process.kill(pid, 'SIGTERM') } catch {}
      await this.waitExit(20000)
    }
    await this.dropSession()
  }

  async dropSession() {
    if (this.session) await this.wd('DELETE', '').catch(() => {})
    this.session = null
  }
}
