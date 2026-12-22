// Typed access to the Rust core (app/src-tauri/src/lib.rs): commands and events.
// The types mirror the Rust structs (serde camelCase).

import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { Theme } from './theme'

export type Phase = 'idle' | 'starting' | 'recording' | 'stopping'
export type TrackKind = 'system' | 'microphone' | 'app'
export type RecordingStatus = 'recording' | 'completed' | 'recovered'

export interface TrackStatus {
  kind: TrackKind
  file: string
  device: string
  frames: number
  rate: number
  /** Of the last ≈50 ms; null is digital silence. */
  peakDbfs: number | null
  rmsDbfs: number | null
  clippedChunks: number
  ended: string | null
  error: string | null
}

export interface RecStatus {
  phase: Phase
  dir: string | null
  elapsedSec: number
  tracks: TrackStatus[]
}

export type Language = 'auto' | 'ru' | 'en'
export type TrDevice = 'auto' | 'gpu' | 'cpu'
export type TrStatus = 'queued' | 'running' | 'done' | 'failed' | 'cancelled'

export interface TranscriptionSettings {
  /** Transcribe after Stop and after crash recovery. */
  auto: boolean
  language: Language
  device: TrDevice
  /** A model id; null takes the best for the device. */
  model: string | null
}

export interface Settings {
  root: string | null
  system: boolean
  microphone: boolean
  sink: string | null
  mic: string | null
  transcription: TranscriptionSettings
  /** Kept by Rust as it is; read through theme.ts normalize(). */
  theme?: Theme
  /** Fields of other versions, kept as they are. */
  [other: string]: unknown
}

/** `transcription` in a recording's metadata.json. */
export interface TranscriptionMeta {
  status: TrStatus
  updatedAt: string
  language: Language
  model: string | null
  backend: string | null
  device: string | null
  languages: string[]
  error: string | null
  elapsedSec: number | null
}

export type Stage = 'preparing' | 'downloading' | 'loading' | 'transcribing' | 'writing'

export interface Progress {
  stage: Stage
  /** Audio done and in total, over all tracks. */
  doneSec: number
  totalSec: number
  download: { file: string; done: number; total: number } | null
  model: string | null
  backend: string | null
  device: string | null
  /** Why the GPU was given up for the CPU. */
  fallback: string | null
}

export interface QueueStatus {
  current: { dir: string; progress: Progress | null } | null
  waiting: string[]
}

export interface Outcome {
  languages: string[]
  model: string
  backend: string
  device: string
  sentences: number
  elapsedSec: number
}

export interface Finished {
  dir: string
  ok: boolean
  cancelled: boolean
  error: string | null
  outcome: Outcome | null
}

export interface Gpu {
  index: number
  name: string
  integrated: boolean
  freeMib: number
  totalMib: number
}

export interface Probe {
  whisper: string
  gpuBuild: boolean
  gpus: Gpu[]
  preferredGpu: number | null
}

export interface ModelEntry {
  id: string
  title: string
  sizeBytes: number
  present: boolean
}

export interface TranscriptionInfo {
  models: ModelEntry[]
  modelsDir: string
  gpuDefault: string
  cpuDefault: string
  transcriber: string | null
  probe: Probe | null
  error: string | null
}

export interface Recovered {
  dir: string
  ok: boolean
  durationSec: number
  error: string | null
}

export interface AppState {
  settings: Settings
  root: string
  status: RecStatus
  transcription: QueueStatus
  recovered: Recovered[] | null
  settingsError: string | null
  configDir: string
  version: string
}

export interface Device {
  index: number
  name: string
  description: string
  rate: number
  channels: number
  monitor: string | null
}

export interface AppStream {
  index: number
  sink: number
  appName: string | null
  binary: string | null
  mediaName: string | null
  corked: boolean
}

export interface AudioSystem {
  serverName: string
  serverVersion: string
  defaultSink: string | null
  defaultSource: string | null
  sinks: Device[]
  sources: Device[]
  apps: AppStream[]
}

export interface TrackSummary {
  kind: TrackKind
  file: string
  durationSec: number
  error: string | null
}

export interface RecordingSummary {
  id: string
  dir: string
  title: string | null
  status: RecordingStatus | null
  startedAt: string | null
  durationSec: number
  tracks: TrackSummary[]
  sizeBytes: number
  /** The tracks' files only; 0 once the audio is deleted. */
  audioBytes: number
  audioDeletedAt: string | null
  transcription: TranscriptionMeta | null
  hasTranscript: boolean
  error: string | null
}

export interface Stopped {
  dir: string
  metadata: { id: string; durationSec: number; status: RecordingStatus }
}

export interface DeletedAudio {
  deleted: number
  freedBytes: number
  errors: { dir: string; error: string }[]
}

export const api = {
  getState: () => invoke<AppState>('get_state'),
  probeAudio: () => invoke<AudioSystem>('probe_audio'),
  saveSettings: (settings: Settings) => invoke<AppState>('save_settings', { settings }),
  pickFolder: () => invoke<AppState>('pick_folder'),
  startRecording: () => invoke<RecStatus>('start_recording'),
  stopRecording: () => invoke<Stopped | null>('stop_recording'),
  stopAndQuit: () => invoke<void>('stop_and_quit'),
  listRecordings: (limit: number) => invoke<RecordingSummary[]>('list_recordings', { limit }),
  openFolder: (path: string) => invoke<void>('open_folder', { path }),
  transcriptionInfo: () => invoke<TranscriptionInfo>('transcription_info'),
  transcribe: (dir: string, fresh = false) => invoke<QueueStatus>('transcribe', { dir, fresh }),
  cancelTranscription: (dir: string) => invoke<QueueStatus>('cancel_transcription', { dir }),
  openTranscript: (dir: string) => invoke<void>('open_transcript', { dir }),
  /** For good; the texts stay. */
  deleteAudio: (dirs: string[]) => invoke<DeletedAudio>('delete_audio', { dirs }),
  /** For good, with the text and the folder. */
  deleteRecording: (dir: string) => invoke<void>('delete_recording', { dir }),
}

/** The frameless window (app/src-tauri/src/window.rs). */
export const win = {
  startDrag: (x: number, y: number) => invoke<void>('window_start_drag', { x, y }),
  getSize: () => invoke<[number, number]>('window_get_size'),
  setSize: (width: number, height: number) => invoke<void>('window_set_size', { width, height }),
  toggleMax: () => invoke<void>('window_toggle_max'),
  minimize: () => invoke<void>('window_minimize'),
  close: () => invoke<void>('window_close'),
}

export const events = {
  status: (f: (s: RecStatus) => void): Promise<UnlistenFn> => listen<RecStatus>('rec:status', (e) => f(e.payload)),
  stopped: (f: (s: Stopped) => void): Promise<UnlistenFn> => listen<Stopped>('rec:stopped', (e) => f(e.payload)),
  recovered: (f: (r: Recovered[]) => void): Promise<UnlistenFn> =>
    listen<Recovered[]>('rec:recovered', (e) => f(e.payload)),
  closeRequested: (f: () => void): Promise<UnlistenFn> => listen('rec:close-requested', () => f()),
  trStatus: (f: (s: QueueStatus) => void): Promise<UnlistenFn> => listen<QueueStatus>('tr:status', (e) => f(e.payload)),
  trFinished: (f: (r: Finished) => void): Promise<UnlistenFn> => listen<Finished>('tr:finished', (e) => f(e.payload)),
}

/** Command errors arrive as strings; anything else is stringified. */
export function errorText(e: unknown): string {
  if (typeof e === 'string') return e
  if (e instanceof Error) return e.message
  return JSON.stringify(e)
}
