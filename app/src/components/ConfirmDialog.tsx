import { useEffect, useRef, type ReactNode } from 'react'

interface Props {
  title: string
  children: ReactNode
  cancel: string
  confirm: string
  /** The answer is being carried out: both buttons wait. */
  busy?: boolean
  onCancel: () => void
  onConfirm: () => void
  /** Test ids: the dialog's, `<prefix>-cancel` and `<prefix>-confirm`. */
  testId: string
  prefix: string
}

/** A question over the window. Escape answers «no», and so does Enter: the focus starts on that button. */
export function ConfirmDialog({ title, children, cancel, confirm, busy, onCancel, onConfirm, testId, prefix }: Props) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current
    dialog?.showModal()
    return () => dialog?.close()
  }, [])
  return (
    <dialog
      ref={ref}
      data-testid={testId}
      onCancel={(e) => {
        e.preventDefault()
        if (!busy) onCancel()
      }}
    >
      <h3>{title}</h3>
      {children}
      <div className="actions">
        <button onClick={onCancel} disabled={busy} data-testid={`${prefix}-cancel`}>
          {cancel}
        </button>
        <button className="danger" onClick={onConfirm} disabled={busy} data-testid={`${prefix}-confirm`}>
          {confirm}
        </button>
      </div>
    </dialog>
  )
}
