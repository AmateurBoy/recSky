import type { QueueStatus, RecordingStatus, RecordingSummary } from '../api'
import { bytes, clock, dateTime, duration, languagesText, percent, TRACK_NAMES } from '../format'

const STATUS: Record<RecordingStatus, { text: string; cls: string }> = {
  completed: { text: 'Готово', cls: 'bg-emerald-100 text-emerald-800 dark:bg-emerald-900/50 dark:text-emerald-200' },
  recovered: { text: 'Восстановлена', cls: 'bg-amber-100 text-amber-800 dark:bg-amber-900/50 dark:text-amber-200' },
  recording: { text: 'Не завершена', cls: 'bg-rose-100 text-rose-800 dark:bg-rose-900/50 dark:text-rose-200' },
}

const muted = 'bg-slate-100 text-slate-700 dark:bg-slate-800 dark:text-slate-200'
const action = 'rounded-lg px-2 py-1 text-sm text-sky-700 hover:bg-sky-50 dark:text-sky-300 dark:hover:bg-slate-800'

interface Props {
  items: RecordingSummary[]
  /** The folder being recorded now: its row reads «Идёт запись». */
  activeDir: string | null
  /** The running recording's time, shown on its row instead of the last saved length. */
  liveElapsedSec: number
  /** The transcription queue: the running job's progress and what waits. */
  queue: QueueStatus | null
  onOpen: (dir: string) => void
  onOpenTranscript: (dir: string) => void
  onTranscribe: (dir: string, fresh: boolean) => void
  onCancel: (dir: string) => void
}

type TrView = { key: string; text: string; cls: string; title?: string }

/** The row's transcription state: the live queue first, then what metadata.json says. */
function transcriptionView(r: RecordingSummary, queue: QueueStatus | null): TrView | null {
  if (queue?.current?.dir === r.dir) {
    const p = queue.current.progress
    const text =
      p?.stage === 'transcribing' ? `Расшифровка ${percent(p.doneSec, p.totalSec)}` : p?.stage === 'downloading' ? 'Скачивание модели' : 'Расшифровка…'
    return { key: 'running', text, cls: 'bg-sky-100 text-sky-800 dark:bg-sky-900/50 dark:text-sky-200' }
  }
  if (queue?.waiting.includes(r.dir)) return { key: 'queued', text: 'В очереди', cls: muted }
  const t = r.transcription
  if (!t) return null
  switch (t.status) {
    case 'done':
      return {
        key: 'done',
        text: t.languages.length ? `Текст: ${languagesText(t.languages)}` : 'Текст готов',
        cls: 'bg-emerald-100 text-emerald-800 dark:bg-emerald-900/50 dark:text-emerald-200',
        title: [t.model, t.device, t.elapsedSec ? `за ${duration(t.elapsedSec)}` : null].filter(Boolean).join(' · '),
      }
    case 'failed':
      return { key: 'failed', text: 'Ошибка расшифровки', cls: 'bg-rose-100 text-rose-800 dark:bg-rose-900/50 dark:text-rose-200', title: t.error ?? '' }
    case 'cancelled':
      return { key: 'cancelled', text: 'Расшифровка отменена', cls: muted }
    // Queued or running in metadata but not in the queue: the app is picking it up again.
    default:
      return { key: 'queued', text: 'В очереди', cls: muted }
  }
}

export function RecentList({ items, activeDir, liveElapsedSec, queue, onOpen, onOpenTranscript, onTranscribe, onCancel }: Props) {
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
        const tr = live ? null : transcriptionView(r, queue)
        const busy = tr?.key === 'running' || tr?.key === 'queued'
        const canTranscribe = !live && r.status !== null && r.status !== 'recording' && r.tracks.length > 0
        return (
          <li
            key={r.dir}
            className="flex items-center gap-3 py-2"
            data-testid="recent-item"
            data-id={r.id}
            data-status={r.status ?? ''}
            data-transcription={tr?.key ?? ''}
          >
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{r.title || dateTime(r.startedAt)}</span>
                <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${st.cls}`}>{st.text}</span>
                {tr && (
                  <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${tr.cls}`} title={tr.title} data-testid="tr-badge">
                    {tr.text}
                  </span>
                )}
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
              {tr?.key === 'failed' && tr.title && (
                <div className="truncate text-xs text-rose-700 dark:text-rose-300" title={tr.title}>
                  {tr.title}
                </div>
              )}
            </div>
            {r.hasTranscript && !busy && (
              <button className={action} onClick={() => onOpenTranscript(r.dir)} data-testid="open-transcript">
                Текст
              </button>
            )}
            {busy ? (
              <button className={action} onClick={() => onCancel(r.dir)} data-testid="cancel-transcription">
                Отменить
              </button>
            ) : (
              canTranscribe && (
                <button
                  className={action}
                  onClick={() => onTranscribe(r.dir, tr?.key === 'done')}
                  title={tr?.key === 'done' ? 'Расшифровать заново с текущими настройками' : 'Расшифровать запись'}
                  data-testid="transcribe"
                >
                  {tr?.key === 'done' ? 'Заново' : tr?.key === 'failed' || tr?.key === 'cancelled' ? 'Повторить' : 'Расшифровать'}
                </button>
              )
            )}
            <button className={action} onClick={() => onOpen(r.dir)}>
              Папка
            </button>
          </li>
        )
      })}
    </ul>
  )
}
