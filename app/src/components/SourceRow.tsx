import type { AudioSystem, Device, TrackStatus } from '../api'
import { deviceLabel } from '../format'
import { LevelMeter } from './LevelMeter'

interface Props {
  id: 'system' | 'microphone'
  title: string
  hint: string
  enabled: boolean
  /** The chosen device name; null follows the default one. */
  device: string | null
  devices: Device[]
  defaultDevice: string | null
  audio: AudioSystem | null
  /** The live track while recording. */
  track: TrackStatus | null
  locked: boolean
  onToggle: (on: boolean) => void
  onDevice: (name: string | null) => void
}

export function SourceRow(p: Props) {
  const def = p.devices.find((d) => d.name === p.defaultDevice)
  const missing = p.device !== null && !p.devices.some((d) => d.name === p.device)
  const live = p.track
  const state = live?.error ? `Ошибка: ${live.error}` : live?.ended ? `Дорожка закончилась: ${live.ended}` : null

  return (
    <div className="rounded-xl border border-slate-200 p-4 dark:border-slate-700" data-testid={`source-${p.id}`}>
      <div className="flex flex-wrap items-center gap-3">
        <label className="flex cursor-pointer items-center gap-2 font-medium">
          <input
            type="checkbox"
            className="size-4 accent-sky-500"
            checked={p.enabled}
            disabled={p.locked}
            onChange={(e) => p.onToggle(e.target.checked)}
            data-testid={`toggle-${p.id}`}
          />
          {p.title}
        </label>
        <select
          className="ml-auto max-w-[60%] min-w-0 flex-1 truncate rounded-lg border border-slate-300 bg-white px-2 py-1 text-sm disabled:opacity-60 dark:border-slate-600 dark:bg-slate-800"
          value={p.device ?? ''}
          disabled={p.locked || !p.enabled}
          onChange={(e) => p.onDevice(e.target.value === '' ? null : e.target.value)}
          data-testid={`device-${p.id}`}
        >
          <option value="">По умолчанию{def ? ` — ${def.description}` : ''}</option>
          {p.devices.map((d) => (
            <option key={d.name} value={d.name}>
              {d.description}
            </option>
          ))}
          {missing && <option value={p.device!}>{p.device} (не подключено)</option>}
        </select>
      </div>
      <p className="mt-1 text-xs text-slate-500 dark:text-slate-400">{p.hint}</p>
      <div className="mt-3">
        <LevelMeter track={p.enabled ? live : null} testId={`meter-${p.id}`} />
      </div>
      {live && (
        <p className="mt-1 truncate text-xs text-slate-500 dark:text-slate-400" data-testid={`live-device-${p.id}`}>
          Пишется: {deviceLabel(p.audio, live.device)}
        </p>
      )}
      {state && <p className="mt-1 text-xs text-rose-600 dark:text-rose-400">{state}</p>}
    </div>
  )
}
