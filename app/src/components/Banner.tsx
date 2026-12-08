import type { ReactNode } from 'react'

const TONES = {
  error: 'border-rose-300 bg-rose-50 text-rose-900 dark:border-rose-800 dark:bg-rose-950/60 dark:text-rose-100',
  warn: 'border-amber-300 bg-amber-50 text-amber-900 dark:border-amber-800 dark:bg-amber-950/60 dark:text-amber-100',
  info: 'border-sky-300 bg-sky-50 text-sky-900 dark:border-sky-800 dark:bg-sky-950/60 dark:text-sky-100',
}

export function Banner({
  tone,
  children,
  onClose,
  testId,
}: {
  tone: keyof typeof TONES
  children: ReactNode
  onClose?: () => void
  testId?: string
}) {
  return (
    <div className={`flex items-start gap-3 rounded-xl border px-4 py-3 text-sm ${TONES[tone]}`} data-testid={testId}>
      <div className="min-w-0 flex-1 break-words">{children}</div>
      {onClose && (
        <button className="opacity-60 hover:opacity-100" onClick={onClose} aria-label="Закрыть">
          ✕
        </button>
      )}
    </div>
  )
}
