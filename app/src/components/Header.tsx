import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from 'react'
import { win } from '../api'

interface Props {
  server: string
  settingsOpen: boolean
  locked: boolean
  onRefresh: () => void
  onSettings: () => void
  onError: (e: unknown) => void
}

/** The window's own title bar: the window has no frame. */
export function Header({ server, settingsOpen, locked, onRefresh, onSettings, onError }: Props) {
  const ref = useRef<HTMLElement>(null)

  // The move starts only once the pointer has moved with the button held, from the press point: a double click
  // still reaches the page, which it would not once the window manager holds the pointer.
  useEffect(() => {
    let press: { x: number; y: number } | null = null
    const down = (e: MouseEvent) => {
      const t = e.target instanceof Element ? e.target : null
      const onBar = e.button === 0 && e.detail <= 1 && t && ref.current?.contains(t) && !t.closest('button')
      press = onBar ? { x: e.screenX, y: e.screenY } : null
    }
    const move = (e: MouseEvent) => {
      if (!press) return
      if (!(e.buttons & 1)) press = null
      else if (Math.abs(e.screenX - press.x) + Math.abs(e.screenY - press.y) >= 4) {
        win.startDrag(press.x, press.y).catch(() => {})
        press = null
      }
    }
    const up = () => {
      press = null
    }
    window.addEventListener('mousedown', down, true)
    window.addEventListener('mousemove', move, true)
    window.addEventListener('mouseup', up, true)
    return () => {
      window.removeEventListener('mousedown', down, true)
      window.removeEventListener('mousemove', move, true)
      window.removeEventListener('mouseup', up, true)
    }
  }, [])

  return (
    <header
      ref={ref}
      onDoubleClick={(e) => {
        if (!(e.target as Element).closest('button')) win.toggleMax().catch(onError)
      }}
    >
      <h1>recSky</h1>
      <span className="server" title={server} data-testid="server">
        {server}
      </span>
      <button onClick={onRefresh} disabled={locked} title="Перечитать устройства и приложения">
        Обновить
      </button>
      <button className={`icon ${settingsOpen ? 'active' : ''}`} onClick={onSettings} title="Настройки" data-testid="settings-open">
        ⚙
      </button>
      <button className="icon" onClick={() => win.minimize().catch(onError)} title="Свернуть" data-testid="window-minimize">
        –
      </button>
      <button className="icon" onClick={() => win.close().catch(onError)} title="Закрыть" data-testid="window-close">
        ✕
      </button>
    </header>
  )
}

/** The corner that resizes the frameless window: the pointer's shift from the press point sets the new size. */
export function ResizeGrip() {
  const start = async (event: ReactPointerEvent<HTMLDivElement>) => {
    event.preventDefault()
    const grip = event.currentTarget
    const { screenX, screenY, pointerId } = event
    grip.setPointerCapture(pointerId)
    let size: [number, number] | null = null
    let frame = 0
    const move = (e: PointerEvent) => {
      if (frame || !size) return
      const [w, h] = size
      frame = requestAnimationFrame(() => {
        frame = 0
        win.setSize(w + e.screenX - screenX, h + e.screenY - screenY).catch(() => {})
      })
    }
    const up = () => {
      grip.removeEventListener('pointermove', move)
      grip.removeEventListener('pointerup', up)
      grip.removeEventListener('pointercancel', up)
    }
    grip.addEventListener('pointermove', move)
    grip.addEventListener('pointerup', up)
    grip.addEventListener('pointercancel', up)
    size = await win.getSize().catch(() => null)
  }
  return <div id="resize-grip" onPointerDown={start} />
}
