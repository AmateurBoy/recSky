// The palettes of Lotsman and how one is put on the window. Ported from Lotsman's ui/palettes.js
// (MIT, (c) 2026 Marchenko Ilya, Artem Starikov, Volodymyr Dublya), without its editor of own colours.
// The choice lives in settings.json → theme: { mode, palette }; Rust keeps the key as it is.

export type Mode = 'system' | 'light' | 'dark'
type Variant = 'light' | 'dark'
type Token = 'bg' | 'fg' | 'muted' | 'line' | 'hover' | 'accent' | 'success' | 'failed' | 'running' | 'neutral'
type Colors = Record<Token, string> & { check?: string }

export interface Palette {
  id: string
  name: string
  light: Colors
  dark: Colors
}

export interface Theme {
  mode: Mode
  palette: string
}

// «Стандартная» repeats index.css. check is the colour of WebKitGTK's checkboxes; elsewhere it is the accent.
export const PALETTES: Palette[] = [
  {
    id: 'default',
    name: 'Стандартная',
    light: { bg: '#ffffff', fg: '#1f2328', muted: '#656d76', line: '#e4e7eb', hover: '#f4f5f7', accent: '#0969da', success: '#2ea043', failed: '#da3633', running: '#d4a017', neutral: '#8b949e', check: '#0075ff' },
    dark: { bg: '#16181c', fg: '#e6e8eb', muted: '#8b949e', line: '#2a2e35', hover: '#1f2329', accent: '#4493f8', success: '#2ea043', failed: '#da3633', running: '#d4a017', neutral: '#8b949e', check: '#99c8ff' },
  },
  {
    id: 'graphite',
    name: 'Графит',
    light: { bg: '#f5f5f4', fg: '#262626', muted: '#686868', line: '#dcdcda', hover: '#ebebea', accent: '#4a6a8a', success: '#3f8f4f', failed: '#c4403a', running: '#b8860b', neutral: '#8c8c8c' },
    dark: { bg: '#1e1e1e', fg: '#d8d8d8', muted: '#929292', line: '#343434', hover: '#2a2a2a', accent: '#7aa2c8', success: '#5fae6b', failed: '#e06c66', running: '#d6a83c', neutral: '#7a7a7a' },
  },
  {
    id: 'ocean',
    name: 'Океан',
    light: { bg: '#f4f8fb', fg: '#14273a', muted: '#566d80', line: '#d5e2ec', hover: '#e6eff6', accent: '#0b72b9', success: '#1f9d6b', failed: '#d43f3a', running: '#c98a00', neutral: '#8296a8' },
    dark: { bg: '#0f1b26', fg: '#dce8f2', muted: '#8aa1b4', line: '#223546', hover: '#172839', accent: '#4fb0f0', success: '#3cc48b', failed: '#f06560', running: '#f0b429', neutral: '#6f8597' },
  },
  {
    id: 'forest',
    name: 'Лес',
    light: { bg: '#f6f8f4', fg: '#1f2a1f', muted: '#5b6b58', line: '#d9e2d3', hover: '#ebf1e6', accent: '#2f7d4a', success: '#3c9a3c', failed: '#c2453b', running: '#c08a1e', neutral: '#8a9a86' },
    dark: { bg: '#141a14', fg: '#dde6d8', muted: '#8fa08a', line: '#283327', hover: '#1c251c', accent: '#6cc38a', success: '#58b858', failed: '#e0675c', running: '#e2b04a', neutral: '#748370' },
  },
  {
    id: 'sunset',
    name: 'Закат',
    light: { bg: '#fdf8f3', fg: '#2e2119', muted: '#765f50', line: '#eddccd', hover: '#f8ece1', accent: '#c4513a', success: '#4f9a52', failed: '#c0392b', running: '#c98200', neutral: '#a08f82' },
    dark: { bg: '#1d1612', fg: '#f0e4da', muted: '#a8917f', line: '#3b2d24', hover: '#271e18', accent: '#f08a5d', success: '#6fbf6f', failed: '#ef6a5a', running: '#f2b84b', neutral: '#8f7d70' },
  },
  {
    id: 'lilac',
    name: 'Сирень',
    light: { bg: '#faf8fd', fg: '#261f33', muted: '#686080', line: '#e3ddee', hover: '#f1edf8', accent: '#7444c8', success: '#2f9e6e', failed: '#d1435b', running: '#c2861a', neutral: '#958ca8' },
    dark: { bg: '#17141f', fg: '#e6e0f2', muted: '#9a90b0', line: '#2e2841', hover: '#211c2d', accent: '#b392f0', success: '#4cc38a', failed: '#f0718a', running: '#e8b14a', neutral: '#7d748f' },
  },
  {
    id: 'sepia',
    name: 'Сепия',
    light: { bg: '#f4ecd8', fg: '#3b2f1e', muted: '#6e5f48', line: '#dccfb0', hover: '#ebe0c6', accent: '#8b5e1a', success: '#557f2c', failed: '#a83e2b', running: '#a87a0a', neutral: '#958670' },
    dark: { bg: '#2a2418', fg: '#e8dcc0', muted: '#a8987a', line: '#41382a', hover: '#332b1e', accent: '#d9a54a', success: '#8fbf5a', failed: '#e07a5f', running: '#e0b450', neutral: '#8a7d65' },
  },
  {
    id: 'contrast',
    name: 'Высокий контраст',
    light: { bg: '#ffffff', fg: '#000000', muted: '#3d3d3d', line: '#8a8a8a', hover: '#e8e8e8', accent: '#0040c1', success: '#006b1f', failed: '#b80000', running: '#8a5a00', neutral: '#5c5c5c' },
    dark: { bg: '#000000', fg: '#ffffff', muted: '#cfcfcf', line: '#7a7a7a', hover: '#1f1f1f', accent: '#5cb8ff', success: '#3fe06a', failed: '#ff5c5c', running: '#ffc933', neutral: '#a8a8a8' },
  },
]

const MODES: readonly unknown[] = ['system', 'light', 'dark']
const TOKENS: Token[] = ['bg', 'fg', 'muted', 'line', 'hover', 'accent', 'success', 'failed', 'running', 'neutral']

export const darkQuery = window.matchMedia('(prefers-color-scheme: dark)')

const paletteOf = (id: string) => PALETTES.find((p) => p.id === id) ?? PALETTES[0]!

/** settings.theme in a shape to trust: the file may have been edited by hand. */
export function normalize(raw: unknown): Theme {
  const t = (raw && typeof raw === 'object' ? raw : {}) as Partial<Theme>
  return {
    mode: MODES.includes(t.mode) ? (t.mode as Mode) : 'system',
    palette: paletteOf(String(t.palette)).id,
  }
}

const variantOf = (theme: Theme): Variant => (theme.mode === 'system' ? (darkQuery.matches ? 'dark' : 'light') : theme.mode)

/** WCAG relative luminance. */
function luminance(color: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(color.slice(i, i + 2), 16) / 255
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
  }) as [number, number, number]
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

/** Text on the accent: white while it reads (contrast from 3), else nearly black. */
const onAccent = (accent: string) => (1.05 / (luminance(accent) + 0.05) >= 3 ? '#ffffff' : '#111111')

/** All CSS variables of a palette in the variant now on the screen. */
export function resolve(theme: Theme, id = theme.palette): Record<string, string> {
  const base = paletteOf(id)[variantOf(theme)]
  const colors: Record<string, string> = {}
  for (const key of TOKENS) colors[key] = base[key]
  colors.check = base.check ?? base.accent
  colors['on-accent'] = onAccent(base.accent)
  return colors
}

/** Sets the theme's colours on <html>. The standard palette in system mode is index.css itself. */
export function apply(theme: Theme) {
  const root = document.documentElement
  const plain = theme.mode === 'system' && theme.palette === 'default'
  for (const [key, value] of Object.entries(resolve(theme))) {
    if (plain) root.style.removeProperty(`--${key}`)
    else root.style.setProperty(`--${key}`, value)
  }
  root.style.colorScheme = plain ? '' : variantOf(theme)
  root.dataset.theme = plain ? '' : `${theme.palette} ${variantOf(theme)}`
}
