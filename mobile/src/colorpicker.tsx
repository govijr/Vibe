// A color picker for custom themes: drag hue, saturation and brightness, or
// tap a swatch. Everything stays on the phone until Apply, which sends one
// theme.set, so dragging never waits on the computer.
import { useMemo, useRef, useState } from 'react'
import { GestureRecognizerState, PanGestureRecognizer, View } from 'nitro-ui-renderer'
import { usePalette } from './theme'
import { Pill, Press, T, useSheet } from './ui'

export type ThemeColors = { bg: number; fg: number; accent: number }
export type ColorKey = keyof ThemeColors

const labels: Record<ColorKey, string> = { bg: 'Background', fg: 'Text', accent: 'Accent' }

/** Hand-picked starting points for each part of a theme. */
const swatches: Record<ColorKey, number[]> = {
  bg: [0x0b0b0c, 0x101418, 0x0e1320, 0x111d17, 0x1c1828, 0x281b20, 0x1c1715, 0x17232e, 0xffffff, 0xf5efe3, 0xedf1f5, 0xf4f0fa],
  fg: [0xf2f2f4, 0xe8ecef, 0xd9e0ee, 0xd5e4d9, 0xe7d8c6, 0xf0dfe0, 0xdce9ee, 0xe2dcf0, 0x1d1d1f, 0x3a3128, 0x1e2833, 0x403650],
  accent: [0x4a6cf7, 0x6aa4ff, 0x57c4d8, 0x3ddc97, 0x58cf94, 0xf2c14e, 0xeca754, 0xf2a33a, 0xef3945, 0xef8793, 0xcf3f68, 0xb996ff],
}

// ---------- HSV ----------

type HSV = { h: number; s: number; v: number }

function toHsv(rgb: number): HSV {
  const r = (rgb >>> 16 & 255) / 255, g = (rgb >>> 8 & 255) / 255, b = (rgb & 255) / 255
  const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min
  let h = 0
  if (d) {
    if (max === r) h = ((g - b) / d) % 6
    else if (max === g) h = (b - r) / d + 2
    else h = (r - g) / d + 4
    h = (h * 60 + 360) % 360
  }
  return { h, s: max ? d / max : 0, v: max }
}

function toRgb({ h, s, v }: HSV): number {
  const c = v * s, x = c * (1 - Math.abs((h / 60) % 2 - 1)), m = v - c
  const [r, g, b] = h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x]
    : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x]
  const byte = (value: number) => Math.round((value + m) * 255)
  return (byte(r) << 16 | byte(g) << 8 | byte(b)) >>> 0
}

const rgba = (rgb: number, alpha = 0xff) => (rgb * 256 + alpha) >>> 0
const hex = (rgb: number) => `#${rgb.toString(16).padStart(6, '0').toUpperCase()}`
const clamp = (value: number) => Math.max(0, Math.min(1, value))

// ---------- the sheet ----------

export function ColorPicker({ initial, start = 'accent', onApply, onClose }: {
  initial: ThemeColors
  start?: ColorKey
  onApply: (colors: ThemeColors) => void
  onClose: () => void
}) {
  const palette = usePalette()
  const { shade, sheet, dismiss } = useSheet(onClose)
  const [colors, setColors] = useState(initial)
  const [key, setKey] = useState<ColorKey>(start)
  // Hue and saturation are kept apart from the RGB value, so dragging
  // brightness to black and back doesn't lose the hue.
  const [hsv, setHsv] = useState(() => toHsv(initial[start]))

  const pickKey = (next: ColorKey) => { setKey(next); setHsv(toHsv(colors[next])) }
  const update = (next: HSV) => {
    setHsv(next)
    setColors(old => ({ ...old, [key]: toRgb(next) }))
  }
  const pickSwatch = (rgb: number) => {
    setHsv(toHsv(rgb))
    setColors(old => ({ ...old, [key]: rgb }))
  }

  const hues = [0, 60, 120, 180, 240, 300, 360].map(h => rgba(toRgb({ h, s: 1, v: 1 })))
  const current = colors[key]

  return <View layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, justifyContent: 'flex-end' }}>
    <View ref={shade.bind} layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0 }} style={{ background: 0x00000059 }}>
      <Press onTap={() => dismiss()} radius={0} layout={{ flex: 1 }}><View /></Press>
    </View>
    <View ref={sheet.bind} layout={{ margin: 10, padding: 18, gap: 16 }}
      style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 30 }}>
      <T size={17} weight="semibold">Custom theme</T>

      {/* What the theme will look like, live. */}
      <View layout={{ height: 96, padding: 14, gap: 10, justifyContent: 'center' }} style={{ background: rgba(colors.bg), cornerRadius: 18 }}>
        <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
          <T size={22} weight="semibold" color={rgba(colors.fg)}>Aa</T>
          <View layout={{ paddingHorizontal: 7, paddingVertical: 2 }} style={{ background: rgba(colors.fg, 0x1f), cornerRadius: 6 }}>
            <T size={13} color={rgba(colors.fg)}>~/gx %</T>
          </View>
          <View layout={{ width: 8, height: 18 }} style={{ background: rgba(colors.accent), cornerRadius: 2 }} />
        </View>
        <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
          <View layout={{ paddingHorizontal: 12, height: 26, justifyContent: 'center' }} style={{ background: rgba(colors.accent), cornerRadius: 13 }}>
            <T size={12} weight="semibold" color={rgba(colors.bg)}>Send</T>
          </View>
          <T size={13} color={rgba(colors.fg, 0x99)}>Muted text looks like this</T>
        </View>
      </View>

      {/* Which part of the theme the sliders change. */}
      <View layout={{ flexDirection: 'row', padding: 3, gap: 3 }} style={{ background: palette.hover, cornerRadius: 14 }}>
        {(['bg', 'fg', 'accent'] as const).map(item => <View key={item} layout={{ flex: 1 }}>
          <Press onTap={() => pickKey(item)} radius={11} background={item === key ? (palette.dark ? palette.faint : palette.bg) : undefined}
            layout={{ minHeight: 34, height: 34, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 6 }}>
            <View layout={{ width: 12, height: 12, borderWidth: 1 }}
              style={{ background: rgba(colors[item]), cornerRadius: 6, borderColor: palette.line }} />
            <T size={13} weight={item === key ? 'semibold' : 'regular'} color={item === key ? palette.ink : palette.muted}>{labels[item]}</T>
          </Press>
        </View>)}
      </View>

      <View layout={{ gap: 14 }}>
        <Slider label="Hue" value={hsv.h / 360} colors={hues} thumb={rgba(toRgb({ h: hsv.h, s: 1, v: 1 }))}
          onChange={value => update({ ...hsv, h: Math.min(359.9, value * 360) })} />
        <Slider label="Saturation" value={hsv.s} thumb={rgba(current)}
          colors={[rgba(toRgb({ ...hsv, s: 0 })), rgba(toRgb({ ...hsv, s: 1 }))]}
          onChange={value => update({ ...hsv, s: value })} />
        <Slider label="Brightness" value={hsv.v} thumb={rgba(current)}
          colors={[0x000000ff, rgba(toRgb({ ...hsv, v: 1 }))]}
          onChange={value => update({ ...hsv, v: value })} />
      </View>

      <View layout={{ flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'space-between', rowGap: 10 }}>
        {swatches[key].map(rgb => <Press key={rgb} onTap={() => pickSwatch(rgb)} radius={15}
          layout={{ width: 30, height: 30, minHeight: 30 }}>
          <View layout={{ width: 30, height: 30, borderWidth: rgb === current ? 2.5 : 1 }}
            style={{ background: rgba(rgb), cornerRadius: 15, borderColor: rgb === current ? palette.accent : palette.line }} />
        </Press>)}
      </View>

      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
        <View layout={{ flex: 1 }}><T size={13} color={palette.muted}>{`${labels[key]}  ${hex(current)}`}</T></View>
        <Pill title="Cancel" onTap={() => dismiss()} />
        <Pill primary title="Apply" onTap={() => dismiss(() => onApply(colors))} />
      </View>
    </View>
  </View>
}

/**
 * A gradient track with a round thumb. Drag anywhere on it: the thumb moves
 * by as much as your finger does, so it's precise even on a small track.
 */
function Slider({ label, value, colors, thumb, onChange }: {
  label: string; value: number; colors: number[]; thumb: number; onChange: (value: number) => void
}) {
  const palette = usePalette()
  const latest = useRef({ value, onChange })
  latest.current = { value, onChange }
  const startValue = useRef(0)
  const THUMB = 28
  const gestures = useMemo(() => {
    const pan = new PanGestureRecognizer()
    pan.onPan = (recognizer, view) => {
      if (recognizer.state === GestureRecognizerState.Began) { startValue.current = latest.current.value; return }
      if (recognizer.state !== GestureRecognizerState.Changed) return
      let width = 300
      try { width = view.getFrame().width } catch { /* keep the guess */ }
      const next = clamp(startValue.current + recognizer.translation(view).x / Math.max(1, width - THUMB))
      if (Math.abs(next - latest.current.value) > 0.001) latest.current.onChange(next)
    }
    return [pan]
  }, [])
  return <View layout={{ gap: 6 }}>
    <T size={12} color={palette.muted}>{label}</T>
    <View gestureRecognizers={gestures} layout={{ height: THUMB + 8, justifyContent: 'center' }}>
      <View layout={{ height: 14, marginHorizontal: 2 }} style={{
        background: { type: 'linear-gradient', colors, start: { x: 0, y: 0.5 }, end: { x: 1, y: 0.5 } }, cornerRadius: 7,
      }} />
      <View layout={{ position: 'absolute', left: THUMB / 2, right: THUMB / 2, top: 4, height: THUMB }}>
        <View layout={{ position: 'absolute', left: `${value * 100}%`, marginLeft: -THUMB / 2, width: THUMB, height: THUMB, borderWidth: 3 }}
          style={{ background: thumb, borderColor: 0xffffffff, cornerRadius: THUMB / 2 }} />
      </View>
    </View>
  </View>
}
