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
  const color = shown.current > 95 ? 'bg-rose-500' : shown.current > 80 ? 'bg-amber-400' : 'bg-emerald-500'

  return (
    <div className="flex items-center gap-3" data-testid={testId} data-peak={track?.peakDbfs ?? ''}>
      <div className="relative h-3 flex-1 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
        <div className={`absolute inset-y-0 left-0 ${color} opacity-60`} style={{ width: `${shown.current}%` }} />
        <div className={`absolute inset-y-0 left-0 ${color}`} style={{ width: `${rms}%` }} />
        {hold.current.value > 0 && (
          <div className="absolute inset-y-0 w-0.5 bg-slate-900 dark:bg-white" style={{ left: `calc(${hold.current.value}% - 1px)` }} />
        )}
      </div>
      <span className="w-20 text-right font-mono text-xs tabular-nums text-slate-500 dark:text-slate-400">
        {track ? dbText(track.peakDbfs) : ''}
      </span>
      <span
        title="Клиппинг: сигнал упирается в 0 dBFS, уменьшите усиление"
        className={`w-10 rounded px-1 text-center text-[10px] font-semibold ${clipped ? 'bg-rose-500 text-white' : 'text-transparent'}`}
      >
        CLIP
      </span>
    </div>
  )
}
