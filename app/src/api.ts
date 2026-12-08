// Typed access to the Rust core (app/src-tauri/src/lib.rs): commands and events.
// The types mirror the Rust structs (serde camelCase).

import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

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

export interface Settings {
  root: string | null
  system: boolean
  microphone: boolean
  sink: string | null
  mic: string | null
  /** Fields of other versions, kept as they are. */
  [other: string]: unknown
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
  error: string | null
}

export interface Stopped {
  dir: string
  metadata: { id: string; durationSec: number; status: RecordingStatus }
}

export const api = {
  getState: () => invoke<AppState>('get_state'),
  probeAudio: () => invoke<AudioSystem>('probe_audio'),
  saveSettings: (settings: Settings) => invoke<AppState>('save_settings', { settings }),
  pickFolder: () => invoke<AppState>('pick_folder'),
  startRecording: () => invoke<RecStatus>('start_recording'),
  stopRecording: () => invoke<Stopped | null>('stop_recording'),
  stopAndQuit: () => invoke<void>('stop_and_quit'),
  listRecordings: (limit = 10) => invoke<RecordingSummary[]>('list_recordings', { limit }),
  openFolder: (path: string) => invoke<void>('open_folder', { path }),
}

export const events = {
  status: (f: (s: RecStatus) => void): Promise<UnlistenFn> => listen<RecStatus>('rec:status', (e) => f(e.payload)),
  stopped: (f: (s: Stopped) => void): Promise<UnlistenFn> => listen<Stopped>('rec:stopped', (e) => f(e.payload)),
  recovered: (f: (r: Recovered[]) => void): Promise<UnlistenFn> =>
    listen<Recovered[]>('rec:recovered', (e) => f(e.payload)),
  closeRequested: (f: () => void): Promise<UnlistenFn> => listen('rec:close-requested', () => f()),
}

/** Command errors arrive as strings; anything else is stringified. */
export function errorText(e: unknown): string {
  if (typeof e === 'string') return e
  if (e instanceof Error) return e.message
  return JSON.stringify(e)
}
