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
    <section className="source" data-testid={`source-${p.id}`}>
      <div className="source-head">
        <label className="check">
          <input
            type="checkbox"
            checked={p.enabled}
            disabled={p.locked}
            onChange={(e) => p.onToggle(e.target.checked)}
            data-testid={`toggle-${p.id}`}
          />
          {p.title}
        </label>
        <select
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
      <p className="note">{p.hint}</p>
      <LevelMeter track={p.enabled ? live : null} testId={`meter-${p.id}`} />
      {live && (
        <p className="note ellipsis" data-testid={`live-device-${p.id}`}>
          Пишется: {deviceLabel(p.audio, live.device)}
        </p>
      )}
      {state && <p className="note error">{state}</p>}
    </section>
  )
}
