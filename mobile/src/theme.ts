import { createContext, createElement, useContext, type ReactNode } from 'react'
import { useColorScheme } from 'nitro-ui-renderer'

/** The desktop app's palette (src/ui/mod.rs), with its dark counterparts. */
export interface Palette {
  dark: boolean
  bg: number
  /** Raised surfaces on bg: grouped lists, cards, sheets. */
  card: number
  ink: number
  body: number
  muted: number
  faint: number
  hover: number
  line: number
  accent: number
  danger: number
  ok: number
  /** Amber, for warnings and modified files. */
  warn: number
  /** Purple, for agent activity and merged things. */
  purple: number
  /** Code blocks and terminal-ish surfaces. */
  code: number
}

/** The same color at another opacity (0–255). */
export const alpha = (color: number, a: number) => ((color - (color & 0xff)) + Math.max(0, Math.min(255, Math.round(a)))) >>> 0

const light: Palette = {
  dark: false,
  bg: 0xffffffff,
  card: 0xf4f4f6ff,
  ink: 0x1d1d1fff,
  body: 0x3a3a3cff,
  muted: 0x8a8a8eff,
  faint: 0xc7c7ccff,
  hover: 0xf2f2f4ff,
  line: 0xe8e8ebff,
  accent: 0x4a6cf7ff,
  danger: 0xcf222eff,
  ok: 0x1a7f37ff,
  warn: 0x9a6700ff,
  purple: 0x8250dfff,
  code: 0xf6f8faff,
}

const dark: Palette = {
  dark: true,
  bg: 0x0b0b0cff,
  card: 0x1a1a1cff,
  ink: 0xf2f2f4ff,
  body: 0xd1d1d6ff,
  muted: 0x8e8e93ff,
  faint: 0x48484aff,
  hover: 0x252528ff,
  line: 0x2a2a2dff,
  accent: 0x7b93ffff,
  danger: 0xff7b72ff,
  ok: 0x3fb950ff,
  warn: 0xd29922ff,
  purple: 0xbc8cffff,
  code: 0x141416ff,
}

export interface HostTheme {
  appearance: string
  dark: boolean
  custom?: { bg: number; fg: number; accent: number }
  palette: { bg: number; fg: number; accent: number } | null
}

const ThemeContext = createContext<HostTheme | undefined>(undefined)
export function ThemeProvider({ theme, children }: { theme?: HostTheme; children: ReactNode }) {
  return createElement(ThemeContext.Provider, { value: theme }, children)
}

function customPalette(p: NonNullable<HostTheme['palette']>, isDark: boolean): Palette {
  const map = (color: number) => {
    const r = color >>> 16 & 255, g = color >>> 8 & 255, b = color & 255
    const t = Math.max(0, Math.min(1, (1 - (r + g + b) / 765) / (1 - 0.115)))
    const channel = (shift: number) => Math.round((p.bg >>> shift & 255) * (1 - t) + (p.fg >>> shift & 255) * t)
    return (channel(16) * 0x1000000 + channel(8) * 0x10000 + channel(0) * 0x100 + 255) >>> 0
  }
  return {
    dark: isDark, card: map(0xf4f4f6),
    bg: (p.bg * 256 + 255) >>> 0, ink: (p.fg * 256 + 255) >>> 0,
    body: map(0x3a3a3c), muted: map(0x8a8a8e), faint: map(0xc7c7cc),
    hover: map(0xf2f2f4), line: map(0xe8e8eb), accent: (p.accent * 256 + 255) >>> 0,
    danger: isDark ? dark.danger : light.danger, ok: isDark ? dark.ok : light.ok,
    warn: isDark ? dark.warn : light.warn, purple: isDark ? dark.purple : light.purple,
    code: map(isDark ? 0xf0f0f2 : 0xf6f8fa),
  }
}

// Every T and Icon asks for the palette, so a custom one is built once per
// color set, not once per render; the same object also keeps memo'd views still.
let cached: { key: string; palette: Palette } | undefined
function cachedPalette(p: NonNullable<HostTheme['palette']>, isDark: boolean) {
  const key = `${p.bg}:${p.fg}:${p.accent}:${isDark}`
  if (cached?.key !== key) cached = { key, palette: customPalette(p, isDark) }
  return cached.palette
}

export function usePalette(): Palette {
  const systemDark = useColorScheme() === 'dark'
  const theme = useContext(ThemeContext)
  if (theme?.palette) return cachedPalette(theme.palette, theme.dark)
  return (theme?.dark ?? systemDark) ? dark : light
}
