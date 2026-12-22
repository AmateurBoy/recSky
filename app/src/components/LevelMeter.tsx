import { useRef } from 'react'
import type { TrackStatus } from '../api'
import { dbText, meterPercent } from '../format'

/** Percent the bar may fall per update (~20 updates a second): about 1.2 s from top to bottom. */
const FALL_PER_TICK = 4
const HOLD_MS = 1500

/**
 * A peak bar with a slow fall and a peak-hold mark, plus the RMS as a darker inner bar.
 * Fed by `rec:status` ticks; without a track it shows an empty scale.
 */
export function LevelMeter({ track, testId }: { track: TrackStatus | null; testId: string }) {
  const shown = useRef(0)
  const hold = useRef({ value: 0, at: 0 })

  const peak = track ? meterPercent(track.peakDbfs) : 0
  const rms = track ? meterPercent(track.rmsDbfs) : 0
  shown.current = track ? Math.max(peak, shown.current - FALL_PER_TICK) : 0
  const now = Date.now()
  if (!track) hold.current = { value: 0, at: now }
  else if (peak >= hold.current.value || now - hold.current.at > HOLD_MS) hold.current = { value: peak, at: now }

  const clipped = track ? track.peakDbfs !== null && track.peakDbfs >= -0.1 : false
  const color = shown.current > 95 ? 'var(--failed)' : shown.current > 80 ? 'var(--running)' : 'var(--success)'

  return (
    <div className="meter" data-testid={testId} data-peak={track?.peakDbfs ?? ''}>
      <div className="meter-bar">
        <div className="peak" style={{ width: `${shown.current}%`, background: color }} />
        <div style={{ width: `${rms}%`, background: color }} />
        {hold.current.value > 0 && <div className="hold" style={{ left: `calc(${hold.current.value}% - 1px)` }} />}
      </div>
      <span className="meter-db">{track ? dbText(track.peakDbfs) : ''}</span>
      <span title="Клиппинг: сигнал упирается в 0 dBFS, уменьшите усиление" className={`meter-clip ${clipped ? 'on' : ''}`}>
        CLIP
      </span>
    </div>
  )
}
