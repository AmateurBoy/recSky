import type { Language, TrDevice, TranscriptionInfo, TranscriptionSettings as TS } from '../api'
import { bytes } from '../format'

interface Props {
  value: TS
  info: TranscriptionInfo | null
  onChange: (patch: Partial<TS>) => void
}

const select =
  'rounded-lg border border-slate-300 bg-white px-2 py-1 text-sm dark:border-slate-600 dark:bg-slate-800'

/** What the transcriber found: which GPU auto mode takes, or why it cannot. */
function deviceHint(info: TranscriptionInfo | null): string {
  if (!info) return 'Проверка видеокарты…'
  if (!info.probe) return info.error ?? 'Транскрибатор не отвечает'
  const gpu = info.probe.gpus.find((g) => g.index === info.probe!.preferredGpu)
  if (gpu) return `Видеокарта: ${gpu.name} (свободно ${gpu.freeMib} из ${gpu.totalMib} МиБ)`
  if (!info.probe.gpuBuild) return 'Транскрибатор собран без поддержки видеокарты: расшифровка на процессоре'
  return 'Дискретной видеокарты нет: расшифровка на процессоре'
}

export function TranscriptionSettings({ value, info, onChange }: Props) {
  const modelLabel = (id: string) => {
    const m = info?.models.find((x) => x.id === id)
    if (!m) return id
    return `${m.title} — ${bytes(m.sizeBytes)}${m.present ? '' : ', скачается при первом запуске'}`
  }
  return (
    <div className="grid gap-3 text-sm" data-testid="transcription-settings">
      <label className="flex items-center gap-2">
        <input
          type="checkbox"
          checked={value.auto}
          onChange={(e) => onChange({ auto: e.target.checked })}
          data-testid="tr-auto"
        />
        Расшифровывать автоматически после записи
      </label>
      <div className="grid grid-cols-[8rem_1fr] items-center gap-x-3 gap-y-2">
        <span className="text-slate-600 dark:text-slate-300">Язык</span>
        <select
          className={select}
          value={value.language}
          onChange={(e) => onChange({ language: e.target.value as Language })}
          data-testid="tr-language"
        >
          <option value="auto">Авто: русский и английский, по фразам</option>
          <option value="ru">Русский</option>
          <option value="en">English</option>
        </select>
        <span className="text-slate-600 dark:text-slate-300">Где считать</span>
        <select
          className={select}
          value={value.device}
          onChange={(e) => onChange({ device: e.target.value as TrDevice })}
          data-testid="tr-device"
        >
          <option value="auto">Авто: видеокарта, если есть</option>
          <option value="gpu">Видеокарта</option>
          <option value="cpu">Процессор</option>
        </select>
        <span className="text-slate-600 dark:text-slate-300">Модель</span>
        <select
          className={select}
          value={value.model ?? ''}
          onChange={(e) => onChange({ model: e.target.value || null })}
          data-testid="tr-model"
        >
          <option value="">
            Авто: {info?.gpuDefault ?? 'large-v3-turbo-q5_0'} на видеокарте, {info?.cpuDefault ?? 'small'} на процессоре
          </option>
          {(info?.models ?? []).map((m) => (
            <option key={m.id} value={m.id}>
              {modelLabel(m.id)}
            </option>
          ))}
        </select>
      </div>
      <p className="text-xs text-slate-500 dark:text-slate-400" data-testid="tr-device-hint">
        {deviceHint(info)}. Модели: <code>{info?.modelsDir ?? '…'}</code>
      </p>
    </div>
  )
}
