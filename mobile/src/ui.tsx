import { useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore, type ReactNode } from 'react'
import {
  AnimationCurve, Image, ScrollView, ScrollViewContent, TapGestureRecognizer, Text, View, useRootContext,
} from 'nitro-ui-renderer'
import type { View as NativeView } from 'nitro-ui-renderer/hybrids'
import { LiquidGlassContainerView, LiquidGlassView, isLiquidGlassSupported } from 'nitro-ui-glass'
import type { SharedViewProps } from 'nitro-ui-renderer'
import { usePalette } from './theme'
import vibeDisplay from './assets/fonts/vibe-Medium.ttf'

import arrowUp from './assets/icons/arrow-up.svg'
import branch from './assets/icons/branch.svg'
import brain from './assets/icons/brain.svg'
import caret from './assets/icons/caret.svg'
import check from './assets/icons/check.svg'
import chevronUp from './assets/icons/chevron-up.svg'
import close from './assets/icons/close.svg'
import command from './assets/icons/command.svg'
import compose from './assets/icons/compose.svg'
import dpad from './assets/icons/dpad.svg'
import keyboard from './assets/icons/keyboard.svg'
import more from './assets/icons/more.svg'
import option from './assets/icons/option.svg'
import shield from './assets/icons/shield.svg'
import shift from './assets/icons/shift.svg'
import tab from './assets/icons/tab.svg'
import chevronDown from './assets/icons/chevron-down.svg'
import chevronLeft from './assets/icons/chevron-left.svg'
import file from './assets/icons/file.svg'
import folder from './assets/icons/folder.svg'
import globe from './assets/icons/globe.svg'
import history from './assets/icons/history.svg'
import plus from './assets/icons/plus.svg'
import stop from './assets/icons/stop.svg'
import terminal from './assets/icons/terminal.svg'
import chat from './assets/icons/chat.svg'
import chevronRight from './assets/icons/chevron-right.svg'
import gear from './assets/icons/gear.svg'
import laptop from './assets/icons/laptop.svg'
import pencil from './assets/icons/pencil.svg'
import refresh from './assets/icons/refresh.svg'
import search from './assets/icons/search.svg'

export const icons = {
  arrowUp, branch, brain, caret, chat, check, chevronDown, chevronLeft, chevronRight, chevronUp, close, command, compose, dpad,
  file, folder, gear, globe, history, keyboard, laptop, more, option, pencil, plus, refresh, search, shield, shift, stop, tab,
  terminal,
}
export type IconName = keyof typeof icons

type LayoutStyleProps = NonNullable<SharedViewProps['layout']>
type Words = string | number | null | undefined | (string | number | null | undefined)[]
const words = (value: Words) => Array.isArray(value) ? value.filter(part => part != null).join('') : String(value ?? '')

/** Text in one of the desktop's few sizes. */
export function T({ children, size = 15, weight = 'regular', color, lines, align, display = false }: {
  children: Words
  size?: number
  weight?: 'regular' | 'medium' | 'semibold' | 'bold'
  color?: number
  lines?: number
  align?: 'start' | 'center' | 'end'
  display?: boolean
}) {
  const palette = usePalette()
  return <Text font={display ? vibeDisplay : undefined} fontSize={size} fontWeight={weight} color={color ?? palette.ink} lineHeight={Math.round(size * 1.4)}
    numberOfLines={lines} textAlign={align}>{words(children)}</Text>
}

export function useTap(action: () => void) {
  const latest = useRef(action)
  latest.current = action
  return useMemo(() => {
    const gesture = new TapGestureRecognizer()
    gesture.onTap = () => { latest.current() }
    return [gesture]
  }, [])
}

/** A ref to any native view, with a stable callback to hand to `ref`. */
export function useNativeRef() {
  return useMemo(() => {
    const holder = {
      current: null as NativeView | null,
      bind: (view: NativeView | null) => { holder.current = view },
    }
    return holder
  }, [])
}

/** Dims a view for a moment and brings it back, as a tap's feedback. */
export function flash(view: NativeView | null) {
  if (!view) return
  try {
    view.opacity = 0.45
    view.animate(0.28, AnimationCurve.EaseOut, () => { view.opacity = 1 }).startAnimation()
  } catch { /* the view went away */ }
}

/** A tappable area. Keeps at least a 44 pt target, and answers a tap with a quick dim. */
export function Press({ onTap, children, layout, background, radius = 10 }: {
  onTap: () => void
  children: ReactNode
  layout?: LayoutStyleProps
  background?: number
  radius?: number
}) {
  const ref = useNativeRef()
  const gestures = useTap(() => { flash(ref.current); onTap() })
  return <View ref={ref.bind} gestureRecognizers={gestures} layout={{ minHeight: 44, justifyContent: 'center', ...layout }}
    style={{ background, cornerRadius: radius }}>{children}</View>
}

/**
 * Children that ease in when they first appear: a fade with a short slide
 * from `from` (points), on a critically damped spring.
 */
export function Appear({ children, from = { x: 0, y: 10 }, delay = 0, duration = 0.42, layout }: {
  children: ReactNode
  from?: { x: number; y: number }
  delay?: number
  duration?: number
  layout?: LayoutStyleProps
}) {
  const ref = useNativeRef()
  useLayoutEffect(() => {
    const view = ref.current
    if (!view) return
    try {
      view.opacity = 0
      view.setTranslation(from.x, from.y, 0)
      view.animateSpring(duration, 1, () => {
        view.opacity = 1
        view.setTranslation(0, 0, 0)
      }).startAnimation(delay)
    } catch { /* not in a window yet */ }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  return <View ref={ref.bind} layout={layout}>{children}</View>
}

export function Icon({ name, size = 20, color }: { name: IconName; size?: number; color?: number }) {
  const palette = usePalette()
  return <Image image={icons[name]} layout={{ width: size, height: size }} style={{ tintColor: color ?? palette.muted }} />
}

/**
 * The app's one icon button: a bare icon in a 44 pt target, no fill or border,
 * like the desktop's toolbar. Its icon sits 12 pt in, so with 8 pt of row
 * padding it lines up with 20 pt page content.
 */
export function IconButton({ name, onTap, color, size = 20, dot }: {
  name: IconName; onTap: () => void; color?: number; size?: number; dot?: boolean
}) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={22} layout={{ width: 44, minHeight: 44, alignItems: 'center' }}>
    <Icon name={name} size={size} color={color ?? palette.body} />
    {dot && <View layout={{ position: 'absolute', top: 10, right: 10, width: 7, height: 7 }}
      style={{ background: palette.accent, cornerRadius: 3.5 }} />}
  </Press>
}

/** A quiet text button, like the desktop's footer controls. */
export function Link({ title, onTap, color, weight = 'regular' }: {
  title: string; onTap: () => void; color?: number; weight?: 'regular' | 'medium'
}) {
  const palette = usePalette()
  return <Press onTap={onTap} layout={{ paddingHorizontal: 6 }}>
    <T size={14} weight={weight} color={color ?? palette.muted}>{title}</T>
  </Press>
}

/** A rounded pill, used for approvals and primary actions. */
export function Pill({ title, onTap, primary = false }: { title: string; onTap: () => void; primary?: boolean }) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={18} background={primary ? palette.ink : palette.hover}
    layout={{ minHeight: 36, paddingHorizontal: 14, alignItems: 'center' }}>
    <T size={14} weight="medium" color={primary ? palette.bg : palette.ink}>{title}</T>
  </Press>
}

export function Row({ title, detail, onTap, icon, badge }: {
  title: string; detail?: string; onTap: () => void; icon?: IconName; badge?: string
}) {
  const palette = usePalette()
  return <Press onTap={onTap} layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 10 }}>
    {icon && <Icon name={icon} size={18} />}
    <View layout={{ flex: 1, gap: 2 }}>
      <T size={15} lines={1}>{title}</T>
      {detail ? <T size={13} color={palette.muted} lines={1}>{detail}</T> : null}
    </View>
    {badge ? <View layout={{ paddingHorizontal: 8, paddingVertical: 3 }} style={{ background: palette.accent, cornerRadius: 9 }}>
      <T size={11} weight="semibold" color={0xffffffff}>{badge}</T>
    </View> : null}
  </Press>
}

/** Undo iOS smart punctuation, which breaks commands, flags and code. */
/** NitroUI has no switch for it, and a before-change hook stops change events. */
export const plain = (text: string) => text
  .replace(/\u2014/g, '--').replace(/\u2013/g, '-')
  .replace(/[\u201c\u201d]/g, '"').replace(/[\u2018\u2019]/g, "'")

export function Divider() {
  const palette = usePalette()
  return <View layout={{ height: 1 }} style={{ background: palette.line }} />
}

export function Dot({ color }: { color: number }) {
  return <View layout={{ width: 6, height: 6 }} style={{ background: color, cornerRadius: 3 }} />
}

/** The window's size in points, kept current through rotation. */
export function useScreenSize() {
  const controller = useRootContext()
  const store = useMemo(() => {
    let snapshot = { width: 0, height: 0 }
    const read = () => {
      try {
        const frame = controller.view.getFrame()
        if (frame.width !== snapshot.width || frame.height !== snapshot.height) snapshot = { width: frame.width, height: frame.height }
      } catch { /* not laid out yet */ }
      return snapshot
    }
    return {
      getSnapshot: read,
      subscribe: (onChange: () => void) => controller.addOnSizeChangedListener(() => onChange()).remove,
    }
  }, [controller])
  return useSyncExternalStore(store.subscribe, store.getSnapshot)
}

export type MenuItem = {
  label: string
  detail?: string
  icon?: IconName
  checked?: boolean
  danger?: boolean
  onPick: () => void
}
export type MenuSection = { title?: string; items: MenuItem[] }

/** A sheet of choices over the screen, like the desktop's popover menus. Tapping outside closes it. */
export function Menu({ sections, onClose }: { sections: MenuSection[]; onClose: () => void }) {
  const palette = usePalette()
  const { shade, sheet, dismiss } = useSheet(onClose)
  const backdrop = useTap(() => dismiss())
  const rows = sections.reduce((count, section) => count + section.items.length + (section.title ? 1 : 0), 0)
  return <View layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, justifyContent: 'flex-end' }}>
    <View ref={shade.bind} gestureRecognizers={backdrop} layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0 }}
      style={{ background: 0x00000040 }} />
    <View ref={sheet.bind} layout={{ marginHorizontal: 10, marginBottom: 10, height: Math.min(520, 24 + rows * 46) }}
      style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 30 }}>
      <ScrollView layout={{ flex: 1 }}>
        <ScrollViewContent layout={{ paddingHorizontal: 8, paddingVertical: 10 }}>
          {sections.map((section, index) => <View key={index}>
            {index > 0 && <View layout={{ height: 1, marginVertical: 6, marginHorizontal: 10 }} style={{ background: palette.line }} />}
            {section.title ? <View layout={{ paddingHorizontal: 12, paddingVertical: 6 }}>
              <T size={12} color={palette.muted}>{section.title}</T>
            </View> : null}
            {section.items.map((item, position) => <Press key={position} radius={12}
              background={item.checked ? palette.hover : undefined}
              onTap={() => dismiss(item.onPick)}
              layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 12 }}>
              {item.icon ? <Icon name={item.icon} size={17} /> : null}
              <View layout={{ flex: 1, gap: 1 }}>
                <T size={15} lines={1} color={item.danger ? palette.danger : palette.ink}>{item.label}</T>
                {item.detail ? <T size={12} lines={1} color={palette.muted}>{item.detail}</T> : null}
              </View>
              {item.checked ? <Icon name="check" size={17} color={palette.accent} /> : null}
            </Press>)}
          </View>)}
        </ScrollViewContent>
      </ScrollView>
    </View>
  </View>
}

/** A small text-and-icon control in the composer, like the desktop's folder and branch pickers. */
export function Chip({ icon, label, onTap, chevron, color }: {
  icon?: IconName; label: string; onTap: () => void; chevron?: 'down' | 'up'; color?: number
}) {
  const palette = usePalette()
  return <Press onTap={onTap} layout={{ flexDirection: 'row', alignItems: 'center', gap: 5, minHeight: 32, paddingHorizontal: 6 }}>
    {icon ? <Icon name={icon} size={15} color={color ?? palette.muted} /> : null}
    <T size={13} lines={1} color={color ?? palette.muted}>{label}</T>
    {chevron ? <Icon name={chevron === 'down' ? 'chevronDown' : 'chevronUp'} size={12} color={color ?? palette.muted} /> : null}
  </Press>
}

/**
 * A sheet that rises over a fading shade and sinks away again. Attach `shade`
 * and `sheet` to the two views; `dismiss` animates out, then closes and runs `then`.
 */
export function useSheet(onClose: () => void) {
  const shade = useNativeRef()
  const sheet = useNativeRef()
  const closing = useRef(false)
  useLayoutEffect(() => {
    const [back, front] = [shade.current, sheet.current]
    if (!back || !front) return
    try {
      back.opacity = 0
      front.opacity = 0
      front.setTranslation(0, 60, 0)
      back.animate(0.25, AnimationCurve.EaseOut, () => { back.opacity = 1 }).startAnimation()
      front.animateSpring(0.45, 0.86, () => { front.opacity = 1; front.setTranslation(0, 0, 0) }).startAnimation()
    } catch { /* not in a window yet */ }
  }, [])
  const dismiss = (then?: () => void) => {
    if (closing.current) return
    closing.current = true
    const [back, front] = [shade.current, sheet.current]
    try {
      back?.animate(0.2, AnimationCurve.EaseIn, () => { back.opacity = 0 }).startAnimation()
      front?.animate(0.2, AnimationCurve.EaseIn, () => { front.opacity = 0; front.setTranslation(0, 50, 0) }).startAnimation()
    } catch { /* gone */ }
    setTimeout(() => { onClose(); then?.() }, 190)
  }
  return { shade, sheet, dismiss }
}

/** A dot that breathes while something is running. */
export function Pulse({ color, size = 7 }: { color: number; size?: number }) {
  const ref = useNativeRef()
  useEffect(() => {
    let live = true
    const beat = (up: boolean) => {
      const view = ref.current
      if (!live || !view) return
      try {
        view.animate(0.7, AnimationCurve.EaseInOut, () => { view.opacity = up ? 1 : 0.25 }).startAnimation()
      } catch { return }
      setTimeout(() => beat(!up), 720)
    }
    beat(false)
    return () => { live = false }
  }, [])
  return <View ref={ref.bind} layout={{ width: size, height: size }} style={{ background: color, cornerRadius: size / 2 }} />
}

// ---------- liquid glass: only for controls that float over content ----------

const glassFallback = (dark: boolean) => dark ? 0x2a2a2df2 : 0xffffffeb

/**
 * Apple's liquid glass (iOS 26+), with a soft solid fill elsewhere. Interactive
 * glass answers a press itself; the fallback dims like `Press`.
 */
export function Glass({ children, layout, radius, onTap, tint }: {
  children?: ReactNode
  layout?: LayoutStyleProps
  radius: number
  onTap?: () => void
  tint?: number
}) {
  const palette = usePalette()
  const ref = useNativeRef()
  const gestures = useTap(() => { if (!isLiquidGlassSupported) flash(ref.current); onTap?.() })
  return <LiquidGlassView ref={ref.bind} interactive={!!onTap} colorScheme={palette.dark ? 'dark' : 'light'} tintColor={tint}
    gestureRecognizers={onTap ? gestures : undefined}
    layout={{ alignItems: 'center', justifyContent: 'center', ...layout }}
    style={{ cornerRadius: radius, background: isLiquidGlassSupported ? undefined : tint ?? glassFallback(palette.dark) }}>
    {children}
  </LiquidGlassView>
}

/** A round glass button with one icon, as Rex and iOS 26 toolbars have. */
export function GlassButton({ name, onTap, size = 44, iconSize, color, dot, tint }: {
  name: IconName; onTap: () => void; size?: number; iconSize?: number; color?: number; dot?: boolean; tint?: number
}) {
  const palette = usePalette()
  return <Glass onTap={onTap} radius={size / 2} tint={tint} layout={{ width: size, height: size }}>
    <Icon name={name} size={iconSize ?? Math.round(size * 0.45)} color={color ?? palette.ink} />
    {dot && <View layout={{ position: 'absolute', top: size * 0.2, right: size * 0.2, width: 8, height: 8 }}
      style={{ background: palette.accent, cornerRadius: 4 }} />}
  </Glass>
}

/** A capsule of glass holding several controls side by side. */
export function GlassPill({ children, height = 44, layout }: { children: ReactNode; height?: number; layout?: LayoutStyleProps }) {
  return <Glass radius={height / 2} layout={{ height, flexDirection: 'row', paddingHorizontal: 4, ...layout }}>{children}</Glass>
}

/** An icon inside a `GlassPill`: no surface of its own. */
export function PillIcon({ name, onTap, color, active }: { name: IconName; onTap: () => void; color?: number; active?: boolean }) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={18} background={active ? palette.accent : undefined}
    layout={{ width: 40, minHeight: 36, height: 36, alignItems: 'center' }}>
    <Icon name={name} size={20} color={active ? 0xffffffff : color ?? palette.ink} />
  </Press>
}

/** Glass shapes that sit close together melt into one, as iOS 26 groups toolbar items. */
export function GlassGroup({ children, spacing = 16, layout }: { children: ReactNode; spacing?: number; layout?: LayoutStyleProps }) {
  return <LiquidGlassContainerView spacing={spacing} layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, ...layout }}>
    {children}
  </LiquidGlassContainerView>
}

/** A rounded tile behind a row's icon, like Settings on iOS. */
export function IconTile({ name, color, background, size = 30 }: { name: IconName; color?: number; background?: number; size?: number }) {
  const palette = usePalette()
  return <View layout={{ width: size, height: size, alignItems: 'center', justifyContent: 'center' }}
    style={{ background: background ?? palette.hover, cornerRadius: size * 0.28 }}>
    <Icon name={name} size={Math.round(size * 0.56)} color={color ?? palette.body} />
  </View>
}

/** An inset, rounded group of rows with hairlines between them. */
export function Card({ children }: { children: ReactNode }) {
  const palette = usePalette()
  const items = (Array.isArray(children) ? children.flat() : [children]).filter(item => item != null && item !== false)
  return <View layout={{ overflow: 'hidden' }} style={{ background: palette.card, cornerRadius: 18 }}>
    {items.map((item, index) => <View key={index}>
      {index > 0 && <View layout={{ height: 1, marginLeft: 56 }} style={{ background: palette.line }} />}
      {item}
    </View>)}
  </View>
}

/** One row of a `Card`: icon tile, title over detail, and a trailing accessory. */
export function CardRow({ icon, iconColor, title, detail, trailing, onTap, danger }: {
  icon?: IconName; iconColor?: number; title: string; detail?: string; trailing?: ReactNode; onTap: () => void; danger?: boolean
}) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={0}
    layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 13, minHeight: 54 }}>
    {icon && <IconTile name={icon} color={iconColor} />}
    <View layout={{ flex: 1, gap: 1 }}>
      <T size={15} lines={1} color={danger ? palette.danger : palette.ink}>{title}</T>
      {detail ? <T size={12} lines={1} color={palette.muted}>{detail}</T> : null}
    </View>
    {trailing === undefined ? <Icon name="chevronRight" size={15} color={palette.faint} /> : trailing}
  </Press>
}
