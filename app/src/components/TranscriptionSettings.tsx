import type { Language, TrDevice, TranscriptionInfo, TranscriptionSettings as TS } from '../api'
import { bytes } from '../format'

interface Props {
  value: TS
  info: TranscriptionInfo | null
  onChange: (patch: Partial<TS>) => void
}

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
    <div data-testid="transcription-settings">
      <label className="check">
        <input
          type="checkbox"
          checked={value.auto}
          onChange={(e) => onChange({ auto: e.target.checked })}
          data-testid="tr-auto"
        />
        Расшифровывать автоматически после записи
      </label>
      <div className="fields">
        <span>Язык</span>
        <select
          value={value.language}
          onChange={(e) => onChange({ language: e.target.value as Language })}
          data-testid="tr-language"
        >
          <option value="auto">Авто: русский и английский, по фразам</option>
          <option value="ru">Русский</option>
          <option value="en">English</option>
        </select>
        <span>Где считать</span>
        <select
          value={value.device}
          onChange={(e) => onChange({ device: e.target.value as TrDevice })}
          data-testid="tr-device"
        >
          <option value="auto">Авто: видеокарта, если есть</option>
          <option value="gpu">Видеокарта</option>
          <option value="cpu">Процессор</option>
        </select>
        <span>Модель</span>
        <select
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
      <p className="note" data-testid="tr-device-hint">
        {deviceHint(info)}. Модели: <code>{info?.modelsDir ?? '…'}</code>
      </p>
    </div>
  )
}
