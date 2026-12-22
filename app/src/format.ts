import type { AudioSystem, TrackKind } from './api'

/** 3725.4 → "01:02:05". */
export function clock(sec: number): string {
  const s = Math.max(0, Math.floor(sec))
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${pad(Math.floor(s / 3600))}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}`
}

/** A recording's length: "0:42", "12:05", "1:02:05". */
export function duration(sec: number): string {
  const s = Math.max(0, Math.round(sec))
  const h = Math.floor(s / 3600)
  const m = Math.floor(s / 60) % 60
  const r = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} Б`
  const units = ['КБ', 'МБ', 'ГБ', 'ТБ']
  let v = n / 1024
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`
}

/** RFC 3339 → "8 дек. 2026, 12:30". */
export function dateTime(iso: string | null): string {
  if (!iso) return '—'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleString('ru-RU', { day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' })
}

export const METER_FLOOR_DB = -60

/** dBFS → 0..100 on a −60…0 dB scale; null (silence) is 0. */
export function meterPercent(db: number | null): number {
  if (db === null || !Number.isFinite(db)) return 0
  return Math.min(100, Math.max(0, ((db - METER_FLOOR_DB) / -METER_FLOOR_DB) * 100))
}

export function dbText(db: number | null): string {
  if (db === null || !Number.isFinite(db) || db < -99) return '−∞'
  return `${db.toFixed(1).replace('-', '−')} dB`
}

export const TRACK_NAMES: Record<TrackKind, string> = {
  system: 'Звук компьютера',
  microphone: 'Микрофон',
  app: 'Приложение',
}

export function serverLabel(a: AudioSystem): string {
  return a.serverName.includes('PipeWire')
    ? `PipeWire (pipewire-pulse) ${a.serverVersion}`
    : `PulseAudio ${a.serverVersion}`
}

/** The human name of a device by its PulseAudio name: a sink's monitor shows as its sink. */
export function deviceLabel(audio: AudioSystem | null, name: string): string {
  if (!audio || !name) return name
  const sink = audio.sinks.find((d) => d.name === name || d.monitor === name)
  if (sink) return sink.description
  const source = audio.sources.find((d) => d.name === name)
  return source ? source.description : name
}

export const LANGUAGE_NAMES: Record<string, string> = { ru: 'русский', en: 'английский' }

/** ["ru", "en"] → "русский и английский". */
export function languagesText(langs: string[]): string {
  const names = langs.map((l) => LANGUAGE_NAMES[l] ?? l)
  return names.length <= 1 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} и ${names[names.length - 1]}`
}

/** 0.341 → "34%". */
export function percent(done: number, total: number): string {
  return `${Math.floor((total > 0 ? Math.min(1, done / total) : 0) * 100)}%`
}

/** plural(3, 'запись', 'записи', 'записей') → "записи". */
export function plural(n: number, one: string, few: string, many: string): string {
  const d = n % 10
  const h = n % 100
  if (d === 1 && h !== 11) return one
  return d >= 2 && d <= 4 && (h < 12 || h > 14) ? few : many
}
