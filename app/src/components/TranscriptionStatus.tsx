import type { Progress, QueueStatus } from '../api'
import { bytes, duration, percent } from '../format'

/** One line about the job in progress, for the record panel and the recordings list. */
export function progressText(p: Progress | null): string {
  if (!p) return 'Подготовка…'
  switch (p.stage) {
    case 'preparing':
      return 'Подготовка…'
    case 'downloading':
      return p.download
        ? `Скачивание модели ${p.download.file}: ${percent(p.download.done, p.download.total)} (${bytes(p.download.done)} из ${bytes(p.download.total)})`
        : 'Скачивание модели…'
    case 'loading':
      return 'Загрузка модели…'
    case 'transcribing':
      return `Расшифровка: ${percent(p.doneSec, p.totalSec)} (${duration(p.doneSec)} из ${duration(p.totalSec)})`
    case 'writing':
      return 'Сохранение текста…'
  }
}

/** The fraction of the bar: bytes while downloading, audio while transcribing. */
function fraction(p: Progress | null): number {
  if (!p) return 0
  if (p.stage === 'downloading' && p.download) return p.download.done / Math.max(1, p.download.total)
  if (p.stage === 'writing') return 1
  return p.totalSec > 0 ? p.doneSec / p.totalSec : 0
}

interface Props {
  queue: QueueStatus | null
  onCancel: (dir: string) => void
}

/** «Статус транскрибации» of the main screen. */
export function TranscriptionStatus({ queue, onCancel }: Props) {
  const current = queue?.current ?? null
  const waiting = queue?.waiting.length ?? 0
  if (!current) {
    return (
      <div className="text-xs text-slate-500 dark:text-slate-400" data-testid="transcription" data-stage="idle">
        Транскрибация: {waiting > 0 ? `в очереди ${waiting}` : 'нет задач'}
      </div>
    )
  }
  const p = current.progress
  const where = p?.device ? (p.backend === 'cpu' ? 'процессор' : p.device) : null
  return (
    <div className="w-60 text-xs" data-testid="transcription" data-stage={p?.stage ?? 'preparing'}>
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate" title={progressText(p)}>
          {progressText(p)}
        </span>
        <button
          className="rounded px-1.5 text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
          onClick={() => onCancel(current.dir)}
          title="Остановить расшифровку"
          data-testid="transcription-cancel"
        >
          ✕
        </button>
      </div>
      <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
        <div className="h-full bg-sky-500 transition-[width]" style={{ width: `${Math.round(fraction(p) * 100)}%` }} />
      </div>
      <div className="mt-1 truncate text-slate-500 dark:text-slate-400">
        {[where, p?.model, waiting > 0 ? `ещё в очереди: ${waiting}` : null].filter(Boolean).join(' · ')}
      </div>
      {p?.fallback && (
        <div className="mt-1 text-amber-700 dark:text-amber-300" title={p.fallback}>
          Видеокарта не справилась, продолжаю на процессоре
        </div>
      )}
    </div>
  )
}
