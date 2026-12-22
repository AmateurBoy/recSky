import type { ReactNode } from 'react'

export function Banner({
  tone,
  children,
  onClose,
  testId,
}: {
  tone: 'error' | 'warn' | 'info'
  children: ReactNode
  onClose?: () => void
  testId?: string
}) {
  return (
    <div className={`banner ${tone}`} data-testid={testId}>
      <div className="selectable">{children}</div>
      {onClose && (
        <button className="small" onClick={onClose} aria-label="Закрыть">
          ✕
        </button>
      )}
    </div>
  )
}
