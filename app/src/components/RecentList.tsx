import type { RecordingStatus, RecordingSummary } from '../api'
import { bytes, clock, dateTime, duration, TRACK_NAMES } from '../format'

const STATUS: Record<RecordingStatus, { text: string; cls: string }> = {
  completed: { text: 'Готово', cls: 'bg-emerald-100 text-emerald-800 dark:bg-emerald-900/50 dark:text-emerald-200' },
  recovered: { text: 'Восстановлена', cls: 'bg-amber-100 text-amber-800 dark:bg-amber-900/50 dark:text-amber-200' },
  recording: { text: 'Не завершена', cls: 'bg-rose-100 text-rose-800 dark:bg-rose-900/50 dark:text-rose-200' },
}

interface Props {
  items: RecordingSummary[]
  /** The folder being recorded now: its row reads «Идёт запись». */
  activeDir: string | null
  /** The running recording's time, shown on its row instead of the last saved length. */
  liveElapsedSec: number
  onOpen: (dir: string) => void
}

export function RecentList({ items, activeDir, liveElapsedSec, onOpen }: Props) {
  if (items.length === 0) {
    return <p className="text-sm text-slate-500 dark:text-slate-400">Записей пока нет.</p>
  }
  return (
    <ul className="divide-y divide-slate-200 dark:divide-slate-700" data-testid="recent">
      {items.map((r) => {
        const live = activeDir !== null && r.dir === activeDir
        const st = live
          ? { text: 'Идёт запись', cls: 'bg-sky-100 text-sky-800 dark:bg-sky-900/50 dark:text-sky-200' }
          : r.status
            ? STATUS[r.status]
            : { text: 'Ошибка', cls: 'bg-rose-100 text-rose-800 dark:bg-rose-900/50 dark:text-rose-200' }
        return (
          <li key={r.dir} className="flex items-center gap-3 py-2" data-testid="recent-item" data-id={r.id} data-status={r.status ?? ''}>
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="font-medium">{r.title || dateTime(r.startedAt)}</span>
                <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${st.cls}`}>{st.text}</span>
              </div>
              <div className="truncate text-xs text-slate-500 dark:text-slate-400">
                {r.error ??
                  (live
                    ? [clock(liveElapsedSec), r.tracks.map((t) => TRACK_NAMES[t.kind]).join(' + ')].join(' · ')
                    : null) ??
                  [
                    duration(r.durationSec),
                    r.tracks.map((t) => TRACK_NAMES[t.kind]).join(' + ') || 'без дорожек',
                    bytes(r.sizeBytes),
                  ].join(' · ')}
              </div>
            </div>
            <button
              className="rounded-lg px-2 py-1 text-sm text-sky-700 hover:bg-sky-50 dark:text-sky-300 dark:hover:bg-slate-800"
              onClick={() => onOpen(r.dir)}
            >
              Открыть папку
            </button>
          </li>
        )
      })}
    </ul>
  )
}
