import { useEffect, useRef, useState, type ReactNode } from 'react'
import type { QueueStatus, RecordingStatus, RecordingSummary } from '../api'
import { bytes, clock, dateTime, duration, languagesText, percent, plural, TRACK_NAMES } from '../format'
import { ConfirmDialog } from './ConfirmDialog'

type Tone = 'success' | 'running' | 'failed' | ''

const STATUS: Record<RecordingStatus, { text: string | null; tone: Tone }> = {
  completed: { text: null, tone: 'success' },
  recovered: { text: 'Восстановлена', tone: 'running' },
  recording: { text: 'Не завершена', tone: 'failed' },
}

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
  /** Both resolve when the deletion is over, failed or not; the errors are shown by the window. */
  onDeleteAudio: (dirs: string[]) => Promise<void>
  onDeleteRecording: (dir: string) => Promise<void>
}

type TrView = { key: string; text: string; tone: Tone; title?: string }

/** The row's transcription state: the live queue first, then what metadata.json says. */
function transcriptionView(r: RecordingSummary, queue: QueueStatus | null): TrView | null {
  if (queue?.current?.dir === r.dir) {
    const p = queue.current.progress
    const text =
      p?.stage === 'transcribing' ? `Расшифровка ${percent(p.doneSec, p.totalSec)}` : p?.stage === 'downloading' ? 'Скачивание модели' : 'Расшифровка…'
    return { key: 'running', text, tone: 'running' }
  }
  if (queue?.waiting.includes(r.dir)) return { key: 'queued', text: 'В очереди', tone: 'running' }
  const t = r.transcription
  if (!t) return null
  switch (t.status) {
    case 'done':
      return {
        key: 'done',
        text: t.languages.length ? `Текст: ${languagesText(t.languages)}` : 'Текст готов',
        tone: '',
        title: [t.model, t.device, t.elapsedSec ? `за ${duration(t.elapsedSec)}` : null].filter(Boolean).join(' · '),
      }
    case 'failed':
      return { key: 'failed', text: 'Ошибка расшифровки', tone: 'failed', title: t.error ?? '' }
    case 'cancelled':
      return { key: 'cancelled', text: 'Расшифровка отменена', tone: '' }
    // Queued or running in metadata but not in the queue: the app is picking it up again.
    default:
      return { key: 'queued', text: 'В очереди', tone: 'running' }
  }
}

/** What can be done with a recording now. Rust checks the same again before it deletes anything. */
function rowState(r: RecordingSummary, activeDir: string | null, queue: QueueStatus | null) {
  const live = activeDir !== null && r.dir === activeDir
  const tr = live ? null : transcriptionView(r, queue)
  const busy = tr?.key === 'running' || tr?.key === 'queued'
  const closed = !live && r.status !== null && r.status !== 'recording'
  return {
    live,
    tr,
    busy,
    canTranscribe: closed && !busy && r.audioBytes > 0,
    canDeleteAudio: closed && !busy && r.audioBytes > 0 && r.hasTranscript,
    canDelete: !live && !busy,
  }
}

const nameOf = (r: RecordingSummary) => r.title || (r.startedAt ? dateTime(r.startedAt) : r.id)

type Question = { kind: 'audio'; items: RecordingSummary[] } | { kind: 'recording'; item: RecordingSummary }

export function RecordingsView(p: Props) {
  const [menu, setMenu] = useState<string | null>(null)
  const [question, setQuestion] = useState<Question | null>(null)
  const [deleting, setDeleting] = useState(false)

  const audio = p.items.reduce((sum, r) => sum + r.audioBytes, 0)
  // Only finished texts: after a cancelled or failed new run the audio may still be wanted.
  const ready = p.items.filter((r) => rowState(r, p.activeDir, p.queue).canDeleteAudio && r.transcription?.status === 'done')

  const confirm = async () => {
    if (!question) return
    setDeleting(true)
    if (question.kind === 'audio') await p.onDeleteAudio(question.items.map((r) => r.dir))
    else await p.onDeleteRecording(question.item.dir)
    setDeleting(false)
    setQuestion(null)
  }

  if (p.items.length === 0) return <p className="empty">Записей пока нет.</p>
  return (
    <>
      <div className="bar">
        <span className="note" data-testid="audio-total">
          {p.items.length} {plural(p.items.length, 'запись', 'записи', 'записей')}, аудио занимает {bytes(audio)}
        </span>
        {ready.length > 0 && (
          <button
            className="small"
            onClick={() => setQuestion({ kind: 'audio', items: ready })}
            title="Удалить WAV у записей с готовой расшифровкой, тексты останутся"
            data-testid="delete-audio-all"
          >
            Удалить аудио с готовым текстом
          </button>
        )}
      </div>
      <ul className="rows" data-testid="recent">
        {p.items.map((r) => (
          <Row
            key={r.dir}
            r={r}
            view={p}
            menuOpen={menu === r.dir}
            onMenu={(open) => setMenu(open ? r.dir : null)}
            onAsk={setQuestion}
          />
        ))}
      </ul>
      {question && (
        <ConfirmDialog
          title={question.kind === 'audio' ? 'Удалить аудио?' : 'Удалить запись целиком?'}
          cancel="Отмена"
          confirm={deleting ? 'Удаление…' : question.kind === 'audio' ? 'Удалить аудио' : 'Удалить запись'}
          busy={deleting}
          onCancel={() => setQuestion(null)}
          onConfirm={confirm}
          testId="confirm-delete"
          prefix="delete"
        >
          {question.kind === 'audio' ? <AudioQuestion items={question.items} /> : <RecordingQuestion r={question.item} />}
        </ConfirmDialog>
      )}
    </>
  )
}

function AudioQuestion({ items }: { items: RecordingSummary[] }) {
  const size = bytes(items.reduce((sum, r) => sum + r.audioBytes, 0))
  return (
    <>
      <p>
        {items.length === 1 ? nameOf(items[0]!) : `${items.length} ${plural(items.length, 'запись', 'записи', 'записей')} с готовым текстом`}: освободится{' '}
        <b>{size}</b>. Тексты останутся.
      </p>
      <p className="note">Вернуть аудио нельзя: прослушать или расшифровать заново уже не получится.</p>
    </>
  )
}

function RecordingQuestion({ r }: { r: RecordingSummary }) {
  return (
    <>
      <p>
        {nameOf(r)}
        {r.durationSec > 0 && `, ${duration(r.durationSec)}`}, <b>{bytes(r.sizeBytes)}</b>.
      </p>
      <p className="note">Удалится вся папка: аудио, текст и метаданные. Вернуть запись нельзя.</p>
      <p className="note selectable">{r.dir}</p>
    </>
  )
}

interface RowProps {
  r: RecordingSummary
  view: Props
  menuOpen: boolean
  onMenu: (open: boolean) => void
  onAsk: (q: Question) => void
}

function Row({ r, view, menuOpen, onMenu, onAsk }: RowProps) {
  const { live, tr, busy, canTranscribe, canDeleteAudio, canDelete } = rowState(r, view.activeDir, view.queue)
  const st = live ? { text: 'Идёт запись', tone: 'running' as Tone } : r.status ? STATUS[r.status] : { text: 'Ошибка', tone: 'failed' as Tone }
  const again = tr?.key === 'done'
  const tracks = r.tracks.map((t) => TRACK_NAMES[t.kind]).join(' + ') || 'без дорожек'
  const facts = r.error
    ? [r.error]
    : live
      ? [clock(view.liveElapsedSec), tracks]
      : [duration(r.durationSec), r.audioBytes === 0 && r.audioDeletedAt ? 'аудио удалено' : bytes(r.sizeBytes), tracks]

  return (
    <li className="row" data-testid="recent-item" data-id={r.id} data-status={r.status ?? ''} data-transcription={tr?.key ?? ''}>
      <span className={`dot ${st.tone}`} />
      <div className="row-body">
        <div className="ellipsis">{nameOf(r)}</div>
        <div className="row-meta ellipsis" title={facts.join(' · ')}>
          {st.text && <span className={st.tone}>{st.text} · </span>}
          {facts.join(' · ')}
        </div>
        {tr && (
          <div className="row-meta ellipsis" title={tr.title}>
            <span className={tr.tone} data-testid="tr-badge">
              {tr.text}
            </span>
            {tr.key === 'failed' && tr.title && `: ${tr.title}`}
          </div>
        )}
      </div>
      {r.hasTranscript && !busy && (
        <button className="small" onClick={() => view.onOpenTranscript(r.dir)} data-testid="open-transcript">
          Текст
        </button>
      )}
      {busy && (
        <button className="small" onClick={() => view.onCancel(r.dir)} data-testid="cancel-transcription">
          Отменить
        </button>
      )}
      {canTranscribe && !again && (
        <button className="small" onClick={() => view.onTranscribe(r.dir, false)} title="Расшифровать запись" data-testid="transcribe">
          {tr ? 'Повторить' : 'Расшифровать'}
        </button>
      )}
      <Menu open={menuOpen} onOpen={onMenu}>
        <button onClick={() => view.onOpen(r.dir)}>Открыть папку</button>
        {canTranscribe && again && (
          <button onClick={() => view.onTranscribe(r.dir, true)} title="С текущими настройками" data-testid="transcribe">
            Расшифровать заново
          </button>
        )}
        {canDeleteAudio && (
          <button className="danger" onClick={() => onAsk({ kind: 'audio', items: [r] })} data-testid="delete-audio">
            Удалить аудио · {bytes(r.audioBytes)}
          </button>
        )}
        {canDelete && (
          <button className="danger" onClick={() => onAsk({ kind: 'recording', item: r })} data-testid="delete-recording">
            Удалить запись целиком
          </button>
        )}
      </Menu>
    </li>
  )
}

/** «⋯»: any click or Escape closes it; near the bottom of the window it opens upwards. */
function Menu({ open, onOpen, children }: { open: boolean; onOpen: (open: boolean) => void; children: ReactNode }) {
  const button = useRef<HTMLButtonElement>(null)
  const [upward, setUpward] = useState(false)
  useEffect(() => {
    if (!open) return
    const close = (e: MouseEvent) => {
      if (!button.current?.contains(e.target as Node)) onOpen(false)
    }
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onOpen(false)
    }
    document.addEventListener('click', close)
    document.addEventListener('keydown', key)
    return () => {
      document.removeEventListener('click', close)
      document.removeEventListener('keydown', key)
    }
  })
  return (
    <div className="menu-wrap">
      <button
        ref={button}
        className={`more ${open ? 'open' : ''}`}
        title="Ещё"
        aria-expanded={open}
        onClick={() => {
          setUpward(button.current!.getBoundingClientRect().bottom > window.innerHeight - 150)
          onOpen(!open)
        }}
        data-testid="row-menu"
      >
        ⋯
      </button>
      {open && <div className={`menu ${upward ? 'upward' : ''}`}>{children}</div>}
    </div>
  )
}
