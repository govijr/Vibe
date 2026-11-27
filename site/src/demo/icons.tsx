// Small stroke icons, drawn to match the ones in gx's title bar.
import type { ReactNode } from 'react'

function Svg({ children, size = 15 }: { children: ReactNode; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.25} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {children}
    </svg>
  )
}

export const Folder = () => (
  <Svg>
    <path d="M1.75 4.25v7.5c0 .55.45 1 1 1h10.5c.55 0 1-.45 1-1v-6c0-.55-.45-1-1-1H8L6.5 3.25H2.75c-.55 0-1 .45-1 1z" />
  </Svg>
)
export const Branch = () => (
  <Svg>
    <circle cx="4.5" cy="3.5" r="1.5" />
    <circle cx="4.5" cy="12.5" r="1.5" />
    <circle cx="11.5" cy="5" r="1.5" />
    <path d="M4.5 5v6M11.5 6.5c0 2.5-3 2.5-6 4.5" />
  </Svg>
)
export const TerminalIcon = () => (
  <Svg>
    <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5" />
    <path d="M4.5 6.25 6.5 8l-2 1.75M8 10h3" />
  </Svg>
)
export const Clock = () => (
  <Svg>
    <circle cx="8" cy="8" r="6.25" />
    <path d="M8 4.75V8l2.25 1.5" />
  </Svg>
)
export const SplitV = () => (
  <Svg>
    <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5" />
    <path d="M8 2.75v10.5" />
  </Svg>
)
export const SplitH = () => (
  <Svg>
    <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5" />
    <path d="M1.75 8h12.5" />
  </Svg>
)
export const Globe = () => (
  <Svg>
    <circle cx="8" cy="8" r="6.25" />
    <path d="M1.75 8h12.5M8 1.75c1.75 1.75 2.5 3.9 2.5 6.25S9.75 12.5 8 14.25C6.25 12.5 5.5 10.35 5.5 8S6.25 3.5 8 1.75z" />
  </Svg>
)
export const Close = ({ size = 12 }: { size?: number }) => (
  <Svg size={size}>
    <path d="m4 4 8 8M12 4l-8 8" />
  </Svg>
)
export const Chevron = ({ open }: { open?: boolean }) => (
  <svg width="9" height="9" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth={1.4} strokeLinecap="round" strokeLinejoin="round" style={{ transform: open ? 'rotate(90deg)' : undefined, transition: 'transform .12s' }} aria-hidden="true">
    <path d="m3.5 2 3 3-3 3" />
  </svg>
)
export const Arrow = () => (
  <Svg size={13}>
    <path d="M10 3.5 5.5 8l4.5 4.5" />
  </Svg>
)
export const Reload = () => (
  <Svg size={13}>
    <path d="M13 8a5 5 0 1 1-1.5-3.55M13 2.5v2.5h-2.5" />
  </Svg>
)
export const Check = () => (
  <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="m2.5 6.25 2.25 2.25L9.5 3.5" />
  </svg>
)

// A tinted glyph per file type, standing in for gx's Seti icons.
const KINDS: Record<string, [string, string]> = {
  tsx: ['⚛', '#4aa8d8'],
  ts: ['TS', '#3b82c4'],
  css: ['#', '#a074c4'],
  json: ['{}', '#cbcb41'],
  md: ['M', '#519aba'],
  html: ['<>', '#e37933'],
  svg: ['◇', '#a074c4'],
}

export function FileIcon({ name }: { name: string }) {
  const ext = name.includes('.') ? name.split('.').pop()! : ''
  const [glyph, color] = KINDS[ext] ?? ['≡', 'var(--g-muted)']
  return (
    <span className="w-3.5 flex-none text-center font-mono text-[10px] font-bold" style={{ color }}>
      {glyph}
    </span>
  )
}
