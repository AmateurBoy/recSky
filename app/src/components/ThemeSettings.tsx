import type { CSSProperties } from 'react'
import { PALETTES, resolve, type Mode, type Theme } from '../theme'

/** ⚙ «Оформление»: the mode and Lotsman's palettes, each card in its own colours. */
export function ThemeSettings({ value, onChange }: { value: Theme; onChange: (t: Theme) => void }) {
  return (
    <>
      <div className="fields">
        <span>Тема</span>
        <select value={value.mode} onChange={(e) => onChange({ ...value, mode: e.target.value as Mode })} data-testid="theme-mode">
          <option value="system">Как в системе</option>
          <option value="light">Всегда светлая</option>
          <option value="dark">Всегда тёмная</option>
        </select>
      </div>
      <div className="theme-palettes">
        {PALETTES.map((p) => {
          const c = resolve(value, p.id)
          const vars = Object.fromEntries(['bg', 'fg', 'line', 'muted', 'accent'].map((k) => [`--c-${k}`, c[k]]))
          const active = p.id === value.palette
          return (
            <button
              key={p.id}
              className={`theme-card ${active ? 'active' : ''}`}
              style={vars as CSSProperties}
              aria-pressed={active}
              onClick={() => onChange({ ...value, palette: p.id })}
              data-testid={`palette-${p.id}`}
            >
              <span className="theme-card-name">{p.name}</span>
              <span className="theme-swatches">
                {['accent', 'success', 'failed', 'running'].map((k) => (
                  <i key={k} style={{ background: c[k] }} />
                ))}
              </span>
            </button>
          )
        })}
      </div>
    </>
  )
}
