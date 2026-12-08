import { useCallback, useEffect, useState } from 'react'
import {
  api,
  errorText,
  events,
  type AppState,
  type AudioSystem,
  type QueueStatus,
  type RecStatus,
  type RecordingSummary,
  type Recovered,
  type Settings,
  type TranscriptionInfo,
  type TranscriptionSettings as TrSettings,
} from './api'
import { Banner } from './components/Banner'
import { RecentList } from './components/RecentList'
import { SourceRow } from './components/SourceRow'
import { TranscriptionSettings } from './components/TranscriptionSettings'
import { TranscriptionStatus } from './components/TranscriptionStatus'
import { clock, duration, serverLabel } from './format'

const PHASE_TEXT: Record<RecStatus['phase'], string> = {
  idle: 'Готово к записи',
  starting: 'Запуск…',
  recording: 'Идёт запись',
  stopping: 'Остановка…',
}

export default function App() {
  const [state, setState] = useState<AppState | null>(null)
  const [status, setStatus] = useState<RecStatus | null>(null)
  const [audio, setAudio] = useState<AudioSystem | null>(null)
  const [audioError, setAudioError] = useState<string | null>(null)
  const [recent, setRecent] = useState<RecordingSummary[]>([])
  const [error, setError] = useState<string | null>(null)
  const [recovered, setRecovered] = useState<Recovered[] | null>(null)
  const [confirmQuit, setConfirmQuit] = useState(false)
  const [busy, setBusy] = useState(false)
  const [queue, setQueue] = useState<QueueStatus | null>(null)
  const [trInfo, setTrInfo] = useState<TranscriptionInfo | null>(null)

  const refreshTrInfo = useCallback(() => {
    api.transcriptionInfo().then(setTrInfo, (e) => setError(errorText(e)))
  }, [])

  const refreshRecent = useCallback(() => {
    api.listRecordings(10).then(setRecent, (e) => setError(errorText(e)))
  }, [])

  const refreshAudio = useCallback(() => {
    api.probeAudio().then(
      (a) => {
        setAudio(a)
        setAudioError(null)
      },
      (e) => setAudioError(errorText(e)),
    )
  }, [])

  useEffect(() => {
    const subs = [
      events.status(setStatus),
      events.stopped(() => refreshRecent()),
      events.recovered((r) => {
        setRecovered(r)
        refreshRecent()
      }),
      events.closeRequested(() => setConfirmQuit(true)),
      events.trStatus(setQueue),
      events.trFinished(() => {
        refreshRecent()
        refreshTrInfo()
      }),
    ]
    api.getState().then(
      (s) => {
        setState(s)
        setStatus(s.status)
        setQueue(s.transcription)
        setRecovered(s.recovered)
        refreshRecent()
      },
      (e) => setError(errorText(e)),
    )
    refreshAudio()
    refreshTrInfo()
    const onFocus = () => refreshAudio()
    window.addEventListener('focus', onFocus)
    return () => {
      window.removeEventListener('focus', onFocus)
      subs.forEach((p) => p.then((off) => off()))
    }
  }, [refreshAudio, refreshRecent, refreshTrInfo])

  const save = (patch: Partial<Settings>) => {
    if (!state) return
    api.saveSettings({ ...state.settings, ...patch }).then(
      (s) => {
        setState(s)
        if (patch.root !== undefined) refreshRecent()
      },
      (e) => setError(errorText(e)),
    )
  }

  const saveTranscription = (patch: Partial<TrSettings>) => {
    if (state) save({ transcription: { ...state.settings.transcription, ...patch } })
  }

  const transcribe = (dir: string, fresh: boolean) => {
    api.transcribe(dir, fresh).then(
      (q) => {
        setQueue(q)
        refreshRecent()
      },
      (e) => setError(errorText(e)),
    )
  }

  const cancelTranscription = (dir: string) => {
    api.cancelTranscription(dir).then(
      (q) => {
        setQueue(q)
        refreshRecent()
      },
      (e) => setError(errorText(e)),
    )
  }

  const phase = status?.phase ?? 'idle'
  const locked = phase !== 'idle'
  const settings = state?.settings
  const nothingChosen = settings ? !settings.system && !settings.microphone : true

  const start = async () => {
    setError(null)
    setBusy(true)
    try {
      setStatus(await api.startRecording())
      refreshRecent()
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  const stop = async () => {
    setBusy(true)
    try {
      await api.stopRecording()
      refreshRecent()
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  const pickFolder = async () => {
    try {
      const s = await api.pickFolder()
      setState(s)
      refreshRecent()
    } catch (e) {
      setError(errorText(e))
    }
  }

  const track = (kind: 'system' | 'microphone') => status?.tracks.find((t) => t.kind === kind) ?? null
  const recoveredOk = recovered?.filter((r) => r.ok) ?? []
  const recoveredBad = recovered?.filter((r) => !r.ok) ?? []

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-4 p-5">
      <header className="flex items-center gap-3">
        <h1 className="text-xl font-semibold tracking-tight">recSky</h1>
        <span className="text-xs text-slate-500 dark:text-slate-400" data-testid="server">
          {audio ? serverLabel(audio) : audioError ? 'звуковой сервер недоступен' : 'подключение…'}
        </span>
        <button
          className="ml-auto rounded-lg px-2 py-1 text-xs text-slate-600 hover:bg-slate-100 disabled:opacity-50 dark:text-slate-300 dark:hover:bg-slate-800"
          onClick={refreshAudio}
          disabled={locked}
          title="Перечитать устройства и приложения"
        >
          Обновить устройства
        </button>
      </header>

      {state?.settingsError && <Banner tone="warn">{state.settingsError}</Banner>}
      {audioError && (
        <Banner tone="error" testId="audio-error">
          Нет связи со звуковым сервером: {audioError}. Запись идёт через протокол PulseAudio: на Ubuntu 22.04 его даёт{' '}
          <code>pulseaudio</code>, на 24.04 — <code>pipewire-pulse</code>. Проверьте{' '}
          <code>systemctl --user status pulseaudio pipewire-pulse</code>.
        </Banner>
      )}
      {recoveredOk.length > 0 && (
        <Banner tone="info" onClose={() => setRecovered([])} testId="recovered">
          {recoveredOk.length === 1 ? 'Восстановлена запись' : `Восстановлено записей: ${recoveredOk.length}`}, прерванная
          сбоем: {recoveredOk.map((r) => `${r.dir} (${duration(r.durationSec)})`).join(', ')}. Потеряно не больше 2 с в
          конце.
        </Banner>
      )}
      {recoveredBad.length > 0 && (
        <Banner tone="error" onClose={() => setRecovered([])}>
          Не удалось восстановить: {recoveredBad.map((r) => `${r.dir}: ${r.error}`).join('; ')}
        </Banner>
      )}
      {error && (
        <Banner tone="error" onClose={() => setError(null)} testId="error">
          {error}
        </Banner>
      )}

      <section className="rounded-2xl bg-white p-5 shadow-sm ring-1 ring-slate-200 dark:bg-slate-900 dark:ring-slate-800">
        <div className="flex items-center gap-5">
          {phase === 'recording' || phase === 'stopping' ? (
            <button
              className="flex size-16 shrink-0 items-center justify-center rounded-full bg-slate-800 text-white shadow hover:bg-slate-700 disabled:opacity-50 dark:bg-slate-200 dark:text-slate-900"
              onClick={stop}
              disabled={busy || phase === 'stopping'}
              title="Остановить запись"
              data-testid="stop"
            >
              <span className="size-5 rounded-sm bg-current" />
            </button>
          ) : (
            <button
              className="flex size-16 shrink-0 items-center justify-center rounded-full bg-rose-500 text-white shadow hover:bg-rose-600 disabled:opacity-50"
              onClick={start}
              disabled={busy || phase === 'starting' || nothingChosen || !state}
              title={nothingChosen ? 'Включите звук компьютера или микрофон' : 'Начать запись'}
              data-testid="start"
            >
              <span className="size-6 rounded-full bg-white" />
            </button>
          )}
          <div className="min-w-0">
            <div className="font-mono text-4xl tabular-nums" data-testid="timer">
              {clock(status?.elapsedSec ?? 0)}
            </div>
            <div className="flex items-center gap-2 text-sm" data-testid="phase" data-phase={phase}>
              {phase === 'recording' && <span className="size-2 animate-pulse rounded-full bg-rose-500" />}
              {PHASE_TEXT[phase]}
            </div>
          </div>
          <div className="ml-auto">
            <TranscriptionStatus queue={queue} onCancel={cancelTranscription} />
          </div>
        </div>

        {settings && (
          <div className="mt-5 grid gap-3">
            <SourceRow
              id="system"
              title="Звук компьютера"
              hint="Всё, что играет через устройство вывода: браузер, Discord, Zoom, Meet."
              enabled={settings.system}
              device={settings.sink}
              devices={audio?.sinks ?? []}
              defaultDevice={audio?.defaultSink ?? null}
              audio={audio}
              track={track('system')}
              locked={locked}
              onToggle={(system) => save({ system })}
              onDevice={(sink) => save({ sink })}
            />
            <SourceRow
              id="microphone"
              title="Микрофон"
              hint="Отдельная дорожка microphone.wav."
              enabled={settings.microphone}
              device={settings.mic}
              devices={audio?.sources ?? []}
              defaultDevice={audio?.defaultSource ?? null}
              audio={audio}
              track={track('microphone')}
              locked={locked}
              onToggle={(microphone) => save({ microphone })}
              onDevice={(mic) => save({ mic })}
            />
          </div>
        )}
      </section>

      <section className="rounded-2xl bg-white p-5 shadow-sm ring-1 ring-slate-200 dark:bg-slate-900 dark:ring-slate-800">
        <h2 className="text-sm font-semibold">Папка для записей</h2>
        <div className="mt-2 flex items-center gap-2">
          <code className="min-w-0 flex-1 truncate rounded-lg bg-slate-100 px-2 py-1 text-sm dark:bg-slate-800" data-testid="root" title={state?.root}>
            {state?.root ?? '…'}
          </code>
          <button
            className="rounded-lg border border-slate-300 px-3 py-1 text-sm hover:bg-slate-50 disabled:opacity-50 dark:border-slate-600 dark:hover:bg-slate-800"
            onClick={pickFolder}
            disabled={locked}
            data-testid="pick-folder"
          >
            Выбрать…
          </button>
          <button
            className="rounded-lg px-3 py-1 text-sm text-sky-700 hover:bg-sky-50 dark:text-sky-300 dark:hover:bg-slate-800"
            onClick={() => state && api.openFolder(state.root).catch((e) => setError(errorText(e)))}
          >
            Открыть
          </button>
        </div>
      </section>

      {settings && (
        <section className="rounded-2xl bg-white p-5 shadow-sm ring-1 ring-slate-200 dark:bg-slate-900 dark:ring-slate-800">
          <h2 className="mb-3 text-sm font-semibold">Транскрибация</h2>
          <TranscriptionSettings value={settings.transcription} info={trInfo} onChange={saveTranscription} />
        </section>
      )}

      <section className="rounded-2xl bg-white p-5 shadow-sm ring-1 ring-slate-200 dark:bg-slate-900 dark:ring-slate-800">
        <h2 className="mb-2 text-sm font-semibold">Последние записи</h2>
        <RecentList
          items={recent}
          activeDir={locked ? (status?.dir ?? null) : null}
          liveElapsedSec={status?.elapsedSec ?? 0}
          queue={queue}
          onOpen={(dir) => api.openFolder(dir).catch((e) => setError(errorText(e)))}
          onOpenTranscript={(dir) => api.openTranscript(dir).catch((e) => setError(errorText(e)))}
          onTranscribe={transcribe}
          onCancel={cancelTranscription}
        />
      </section>

      {confirmQuit && (
        <div className="fixed inset-0 flex items-center justify-center bg-black/40 p-6" data-testid="confirm-quit">
          <div className="w-full max-w-sm rounded-2xl bg-white p-5 shadow-xl dark:bg-slate-900">
            <h3 className="font-semibold">Идёт запись</h3>
            <p className="mt-2 text-sm text-slate-600 dark:text-slate-300">
              Остановить запись и выйти? Файлы будут сохранены и закрыты.
            </p>
            <div className="mt-4 flex justify-end gap-2">
              <button
                className="rounded-lg px-3 py-1.5 text-sm hover:bg-slate-100 dark:hover:bg-slate-800"
                onClick={() => setConfirmQuit(false)}
                data-testid="quit-cancel"
              >
                Продолжить запись
              </button>
              <button
                className="rounded-lg bg-rose-500 px-3 py-1.5 text-sm text-white hover:bg-rose-600"
                onClick={() => {
                  setConfirmQuit(false)
                  api.stopAndQuit().catch((e) => setError(errorText(e)))
                }}
                data-testid="quit-confirm"
              >
                Остановить и выйти
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
