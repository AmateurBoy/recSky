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
import { ConfirmDialog } from './components/ConfirmDialog'
import { Header, ResizeGrip } from './components/Header'
import { RecordingsView } from './components/RecordingsView'
import { SourceRow } from './components/SourceRow'
import { ThemeSettings } from './components/ThemeSettings'
import { TranscriptionSettings } from './components/TranscriptionSettings'
import { TranscriptionStatus } from './components/TranscriptionStatus'
import { bytes, clock, duration, serverLabel } from './format'
import { apply, darkQuery, normalize } from './theme'

/** All of them: the list also says how much the audio takes. */
const LIST_LIMIT = 100_000

type View = 'record' | 'recordings' | 'settings'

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
  const [view, setView] = useState<View>('record')
  const [notice, setNotice] = useState<string | null>(null)
  const [trInfo, setTrInfo] = useState<TranscriptionInfo | null>(null)

  const refreshTrInfo = useCallback(() => {
    api.transcriptionInfo().then(setTrInfo, (e) => setError(errorText(e)))
  }, [])

  const refreshRecent = useCallback(() => {
    api.listRecordings(LIST_LIMIT).then(setRecent, (e) => setError(errorText(e)))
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

  // A notice is only a confirmation: it goes by itself.
  useEffect(() => {
    if (!notice) return
    const timer = setTimeout(() => setNotice(null), 6000)
    return () => clearTimeout(timer)
  }, [notice])

  // The theme of the settings on the window; in «as the system» mode it follows the system.
  const theme = normalize(settings?.theme)
  useEffect(() => {
    const show = () => apply({ mode: theme.mode, palette: theme.palette })
    show()
    darkQuery.addEventListener('change', show)
    return () => darkQuery.removeEventListener('change', show)
  }, [theme.mode, theme.palette])

  const deleteAudio = async (dirs: string[]) => {
    setError(null)
    setNotice(null)
    try {
      const done = await api.deleteAudio(dirs)
      if (done.deleted > 0) setNotice(`Аудио удалено, освобождено ${bytes(done.freedBytes)}`)
      if (done.errors.length > 0) setError(`Аудио не удалено: ${done.errors.map((e) => `${e.dir}: ${e.error}`).join('; ')}`)
    } catch (e) {
      setError(errorText(e))
    }
    refreshRecent()
  }

  const deleteRecording = async (dir: string) => {
    setError(null)
    setNotice(null)
    try {
      await api.deleteRecording(dir)
      setNotice('Запись удалена')
    } catch (e) {
      setError(`Запись не удалена: ${errorText(e)}`)
    }
    refreshRecent()
  }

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

  const showError = (e: unknown) => setError(errorText(e))

  return (
    <>
      <Header
        server={audio ? serverLabel(audio) : audioError ? 'звуковой сервер недоступен' : 'подключение…'}
        settingsOpen={view === 'settings'}
        locked={locked}
        onRefresh={refreshAudio}
        onSettings={() => setView(view === 'settings' ? 'record' : 'settings')}
        onError={showError}
      />
      <nav>
        <button
          className={`${view === 'record' ? 'active' : ''} ${phase === 'recording' ? 'alert' : ''}`}
          onClick={() => setView('record')}
          data-testid="tab-record"
        >
          Запись
        </button>
        <button className={view === 'recordings' ? 'active' : ''} onClick={() => setView('recordings')} data-testid="tab-recordings">
          Записи
        </button>
      </nav>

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
      {notice && (
        <Banner tone="info" onClose={() => setNotice(null)} testId="notice">
          {notice}
        </Banner>
      )}

      {/* The tabs stay in the page and hide, so the meters and the open choices keep their state. */}
      <main hidden={view !== 'record'}>
        <section className="recorder">
          {phase === 'recording' || phase === 'stopping' ? (
            <button
              className="record-button stop"
              onClick={stop}
              disabled={busy || phase === 'stopping'}
              title="Остановить запись"
              data-testid="stop"
            >
              <i />
            </button>
          ) : (
            <button
              className="record-button"
              onClick={start}
              disabled={busy || phase === 'starting' || nothingChosen || !state}
              title={nothingChosen ? 'Включите звук компьютера или микрофон' : 'Начать запись'}
              data-testid="start"
            >
              <i />
            </button>
          )}
          <div>
            <div className="timer" data-testid="timer">
              {clock(status?.elapsedSec ?? 0)}
            </div>
            <div className="phase" data-testid="phase" data-phase={phase}>
              {phase === 'recording' && <span className="dot failed" />}
              {PHASE_TEXT[phase]}
            </div>
          </div>
        </section>
        {settings && (
          <>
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
          </>
        )}
        <section>
          <TranscriptionStatus queue={queue} onCancel={cancelTranscription} />
        </section>
      </main>

      <main hidden={view !== 'recordings'}>
        <RecordingsView
          items={recent}
          activeDir={locked ? (status?.dir ?? null) : null}
          liveElapsedSec={status?.elapsedSec ?? 0}
          queue={queue}
          onOpen={(dir) => api.openFolder(dir).catch(showError)}
          onOpenTranscript={(dir) => api.openTranscript(dir).catch(showError)}
          onTranscribe={transcribe}
          onCancel={cancelTranscription}
          onDeleteAudio={deleteAudio}
          onDeleteRecording={deleteRecording}
        />
      </main>

      <main hidden={view !== 'settings'}>
        <section>
          <h2>Папка для записей</h2>
          <div className="folder">
            <code className="path ellipsis" data-testid="root" title={state?.root}>
              {state?.root ?? '…'}
            </code>
            <button onClick={pickFolder} disabled={locked} data-testid="pick-folder">
              Выбрать…
            </button>
            <button onClick={() => state && api.openFolder(state.root).catch(showError)}>Открыть</button>
          </div>
        </section>
        {settings && (
          <>
            <section>
              <h2>Транскрибация</h2>
              <TranscriptionSettings value={settings.transcription} info={trInfo} onChange={saveTranscription} />
            </section>
            <section>
              <h2>Оформление</h2>
              <ThemeSettings value={theme} onChange={(t) => save({ theme: t })} />
            </section>
          </>
        )}
      </main>

      {confirmQuit && (
        <ConfirmDialog
          title="Идёт запись"
          cancel="Продолжить запись"
          confirm="Остановить и выйти"
          onCancel={() => setConfirmQuit(false)}
          onConfirm={() => {
            setConfirmQuit(false)
            api.stopAndQuit().catch(showError)
          }}
          testId="confirm-quit"
          prefix="quit"
        >
          <p>Остановить запись и выйти? Файлы будут сохранены и закрыты.</p>
        </ConfirmDialog>
      )}
      <ResizeGrip />
    </>
  )
}
