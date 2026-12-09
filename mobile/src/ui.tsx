import { useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore, type ReactNode } from 'react'
import {
  AnimationCurve, GestureRecognizerState, Image, PanGestureRecognizer, ScrollView, ScrollViewContent, TapGestureRecognizer, Text,
  TextInput, View, useRootContext,
} from 'nitro-ui-renderer'
import type { TextInputRef } from 'nitro-ui-renderer'
import type { View as NativeView } from 'nitro-ui-renderer/hybrids'
import { LiquidGlassContainerView, LiquidGlassView, isLiquidGlassSupported } from 'nitro-ui-glass'
import type { SharedViewProps } from 'nitro-ui-renderer'
import { alpha, usePalette } from './theme'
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
import sparkle from './assets/icons/sparkle.svg'
import checkCircle from './assets/icons/check-circle.svg'
import xCircle from './assets/icons/x-circle.svg'
import circle from './assets/icons/circle.svg'
import dotCircle from './assets/icons/dot-circle.svg'
import code from './assets/icons/code.svg'
import book from './assets/icons/book.svg'
import diff from './assets/icons/diff.svg'
import arrowDown from './assets/icons/arrow-down.svg'
import tool from './assets/icons/tool.svg'
import listCheck from './assets/icons/list-check.svg'
import image from './assets/icons/image.svg'
import lock from './assets/icons/lock.svg'
import enter from './assets/icons/return.svg'
import paste from './assets/icons/paste.svg'
import lightning from './assets/icons/lightning.svg'
import eye from './assets/icons/eye.svg'
import commit from './assets/icons/commit.svg'
import textLines from './assets/icons/text-lines.svg'
import fold from './assets/icons/fold.svg'

export const icons = {
  arrowUp, branch, brain, caret, chat, check, chevronDown, chevronLeft, chevronRight, chevronUp, close, command, compose, dpad,
  file, folder, gear, globe, history, keyboard, laptop, more, option, pencil, plus, refresh, search, shield, shift, stop, tab,
  terminal, sparkle, checkCircle, xCircle, circle, dotCircle, code, book, diff, arrowDown, tool, listCheck, image, lock,
  enter, paste, lightning, eye, commit, textLines, fold,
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

/**
 * A tap's feedback: the view dips and springs back. Small controls also shrink
 * a little, like iOS buttons; wide rows only dim.
 */
export function flash(view: NativeView | null, shrink = 0.96) {
  if (!view) return
  try {
    view.opacity = 0.5
    if (shrink < 1) view.setScale(shrink, shrink, 1)
    view.animateSpring(0.42, 0.72, () => {
      view.opacity = 1
      if (shrink < 1) view.setScale(1, 1, 1)
    }).startAnimation()
  } catch { /* the view went away */ }
}

/** A tappable area. Keeps at least a 44 pt target, and answers a tap with a quick spring. */
export function Press({ onTap, children, layout, background, radius = 10, shrink = 0.96, border }: {
  onTap: () => void
  children: ReactNode
  layout?: LayoutStyleProps
  background?: number
  radius?: number
  /** How far the control shrinks when tapped; 1 to only dim (for full-width rows). */
  shrink?: number
  border?: number
}) {
  const ref = useNativeRef()
  const gestures = useTap(() => { flash(ref.current, shrink); onTap() })
  return <View ref={ref.bind} gestureRecognizers={gestures}
    layout={{ minHeight: 44, justifyContent: 'center', ...(border !== undefined ? { borderWidth: 1 } : {}), ...layout }}
    style={{ background, cornerRadius: radius, cornerCurve: 'continuous', borderColor: border }}>{children}</View>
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
export function Pill({ title, onTap, primary = false, icon, danger, grow, large }: {
  title: string; onTap: () => void; primary?: boolean; icon?: IconName; danger?: boolean; grow?: boolean; large?: boolean
}) {
  const palette = usePalette()
  const fg = primary ? palette.bg : danger ? palette.danger : palette.ink
  const height = large ? 48 : 36
  return <Press onTap={onTap} radius={height / 2}
    background={primary ? palette.ink : danger ? alpha(palette.danger, 0x1c) : palette.hover}
    layout={{ minHeight: height, height, paddingHorizontal: large ? 20 : 14, alignItems: 'center', justifyContent: 'center',
      flexDirection: 'row', gap: 7, ...(grow ? { flex: 1 } : {}) }}>
    {icon ? <Icon name={icon} size={large ? 18 : 16} color={fg} /> : null}
    <T size={large ? 16 : 14} weight="semibold" color={fg} lines={1}>{title}</T>
  </Press>
}

export function Row({ title, detail, onTap, icon, badge }: {
  title: string; detail?: string; onTap: () => void; icon?: IconName; badge?: string
}) {
  const palette = usePalette()
  return <Press onTap={onTap} shrink={1} layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 10 }}>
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
      style={{ background: 0x00000059 }} />
    <View ref={sheet.bind} layout={{ marginHorizontal: 8, marginBottom: 8, height: Math.min(560, 40 + rows * 50 + sections.length * 12) }}
      style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 32, cornerCurve: 'continuous',
        boxShadow: [{ offsetX: 0, offsetY: 10, blurRadius: 40, color: 0x00000033 }] }}>
      <View layout={{ alignItems: 'center', paddingTop: 8 }}>
        <View layout={{ width: 36, height: 5 }} style={{ background: palette.faint, cornerRadius: 2.5, opacity: 0.6 }} />
      </View>
      <ScrollView layout={{ flex: 1 }} showsVerticalScrollIndicator={false}>
        <ScrollViewContent layout={{ paddingHorizontal: 8, paddingTop: 6, paddingBottom: 12 }}>
          {sections.map((section, index) => <View key={index}>
            {index > 0 && <View layout={{ height: 1, marginVertical: 6, marginHorizontal: 14 }} style={{ background: palette.line }} />}
            {section.title ? <View layout={{ paddingHorizontal: 14, paddingTop: 8, paddingBottom: 4 }}>
              <T size={12} weight="semibold" color={palette.muted}>{section.title.toUpperCase()}</T>
            </View> : null}
            {section.items.map((item, position) => <Press key={position} radius={14} shrink={0.98}
              background={item.checked ? alpha(palette.accent, 0x14) : undefined}
              onTap={() => dismiss(item.onPick)}
              layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 12, minHeight: 50 }}>
              {item.icon ? <IconTile name={item.icon} size={30} color={item.danger ? palette.danger : item.checked ? palette.accent : palette.body}
                background={item.danger ? alpha(palette.danger, 0x18) : item.checked ? alpha(palette.accent, 0x1c) : palette.hover} /> : null}
              <View layout={{ flex: 1, gap: 1 }}>
                <T size={16} lines={1} weight={item.checked ? 'semibold' : 'regular'} color={item.danger ? palette.danger : palette.ink}>{item.label}</T>
                {item.detail ? <T size={12} lines={1} color={palette.muted}>{item.detail}</T> : null}
              </View>
              {item.checked ? <Icon name="check" size={18} color={palette.accent} /> : null}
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
export function Pulse({ color, size = 7, delay = 0 }: { color: number; size?: number; delay?: number }) {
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
    const timer = setTimeout(() => beat(false), delay)
    return () => { live = false; clearTimeout(timer) }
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
    style={{ background: background ?? palette.hover, cornerRadius: size * 0.3, cornerCurve: 'continuous' }}>
    <Icon name={name} size={Math.round(size * 0.56)} color={color ?? palette.body} />
  </View>
}

/** An inset, rounded group of rows with hairlines between them. */
export function Card({ children }: { children: ReactNode }) {
  const palette = usePalette()
  const items = (Array.isArray(children) ? children.flat() : [children]).filter(item => item != null && item !== false)
  return <View layout={{ overflow: 'hidden' }} style={{ background: palette.card, cornerRadius: 20, cornerCurve: 'continuous' }}>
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
  return <Press onTap={onTap} radius={0} shrink={1}
    layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 13, minHeight: 56 }}>
    {icon && <IconTile name={icon} color={iconColor} />}
    <View layout={{ flex: 1, gap: 1 }}>
      <T size={15} lines={1} color={danger ? palette.danger : palette.ink}>{title}</T>
      {detail ? <T size={12} lines={1} color={palette.muted}>{detail}</T> : null}
    </View>
    {trailing === undefined ? <Icon name="chevronRight" size={15} color={palette.faint} /> : trailing}
  </Press>
}

// ---------- the polished kit: headers, avatars, badges, empty states ----------

/**
 * A screen's top bar: a glass back button, a centered title (tappable when it
 * opens a switcher) and trailing actions. Both sides share a width, so the
 * title stays centered.
 */
export function Header({ title, subtitle, onBack, onTitle, trailing, side = 92, dark }: {
  title: string; subtitle?: string; onBack?: () => void; onTitle?: () => void; trailing?: ReactNode; side?: number; dark?: boolean
}) {
  const palette = usePalette()
  const ink = dark ? 0xf2f2f4ff : palette.ink
  const muted = dark ? 0x8e8e93ff : palette.muted
  const heading = <View layout={{ alignItems: 'center', gap: 1 }}>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 4, maxWidth: '100%' }}>
      <View layout={{ flexShrink: 1 }}><T size={16} weight="semibold" color={ink} lines={1} align="center">{title}</T></View>
      {onTitle ? <Icon name="chevronDown" size={12} color={muted} /> : null}
    </View>
    {subtitle ? <T size={12} color={muted} lines={1} align="center">{subtitle}</T> : null}
  </View>
  return <View layout={{ flexDirection: 'row', alignItems: 'center', paddingHorizontal: 12, height: 58, gap: 6 }}>
    <View layout={{ width: side, flexDirection: 'row' }}>
      {onBack ? <GlassButton name="chevronLeft" size={42} onTap={onBack} color={ink} tint={dark ? 0x2a2a2eff : undefined} /> : null}
    </View>
    <View layout={{ flex: 1, alignItems: 'center' }}>
      {onTitle ? <Press onTap={onTitle} radius={12} layout={{ paddingHorizontal: 8, maxWidth: '100%' }}>{heading}</Press> : heading}
    </View>
    <View layout={{ width: side, flexDirection: 'row', justifyContent: 'flex-end' }}>{trailing}</View>
  </View>
}

/** The agent's mark: a sparkle on an accent-to-purple gradient. */
export function AgentAvatar({ size = 26 }: { size?: number }) {
  const palette = usePalette()
  return <View layout={{ width: size, height: size, alignItems: 'center', justifyContent: 'center' }}
    style={{
      cornerRadius: size * 0.32, cornerCurve: 'continuous',
      background: { type: 'linear-gradient', colors: [palette.accent, palette.purple], start: { x: 0, y: 0 }, end: { x: 1, y: 1 } },
    }}>
    <Icon name="sparkle" size={Math.round(size * 0.6)} color={0xffffffff} />
  </View>
}

export type Tone = 'accent' | 'ok' | 'danger' | 'warn' | 'purple' | 'muted'
export function useTone(tone: Tone) {
  const palette = usePalette()
  return tone === 'muted' ? palette.muted : palette[tone]
}

/** A small rounded label, tinted by tone. */
export function Badge({ text, tone = 'accent', icon, solid }: { text: string; tone?: Tone; icon?: IconName; solid?: boolean }) {
  const color = useTone(tone)
  return <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 4, paddingHorizontal: 8, height: 22 }}
    style={{ background: solid ? color : alpha(color, 0x1f), cornerRadius: 11 }}>
    {icon ? <Icon name={icon} size={12} color={solid ? 0xffffffff : color} /> : null}
    <T size={11} weight="semibold" color={solid ? 0xffffffff : color} lines={1}>{text}</T>
  </View>
}

/** Three dots that breathe one after another, while the agent thinks. */
export function TypingDots({ color }: { color?: number }) {
  const palette = usePalette()
  const tint = color ?? palette.muted
  return <View layout={{ flexDirection: 'row', gap: 4, alignItems: 'center', height: 18 }}>
    {[0, 1, 2].map(index => <Pulse key={index} color={tint} size={6} delay={index * 180} />)}
  </View>
}

/** A placeholder bar that breathes while content loads. */
export function Skeleton({ width = '100%', height = 14, radius = 7 }: { width?: number | `${number}%`; height?: number; radius?: number }) {
  const palette = usePalette()
  const ref = useNativeRef()
  useEffect(() => {
    let live = true
    const beat = (up: boolean) => {
      const view = ref.current
      if (!live || !view) return
      try { view.animate(0.8, AnimationCurve.EaseInOut, () => { view.opacity = up ? 1 : 0.45 }).startAnimation() } catch { return }
      setTimeout(() => beat(!up), 820)
    }
    beat(false)
    return () => { live = false }
  }, [])
  return <View ref={ref.bind} layout={{ width, height }} style={{ background: palette.hover, cornerRadius: radius }} />
}

/** A few skeleton rows in a card, for lists that are loading. */
export function SkeletonList({ rows = 4 }: { rows?: number }) {
  const palette = usePalette()
  return <View layout={{ paddingVertical: 6 }} style={{ background: palette.card, cornerRadius: 20 }}>
    {Array.from({ length: rows }, (_, index) => <View key={index}
      layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 14, height: 52 }}>
      <Skeleton width={28} height={28} radius={9} />
      <View layout={{ flex: 1, gap: 7 }}>
        <Skeleton width={index % 2 ? '55%' : '72%'} height={12} />
        <Skeleton width="35%" height={9} />
      </View>
    </View>)}
  </View>
}

/** A centered icon, title, note and optional action, for empty screens. */
export function EmptyState({ icon, title, body, action, onAction, tone = 'muted' }: {
  icon: IconName; title: string; body?: string; action?: string; onAction?: () => void; tone?: Tone
}) {
  const palette = usePalette()
  const color = useTone(tone)
  return <Appear layout={{ alignItems: 'center', paddingVertical: 56, paddingHorizontal: 32, gap: 10 }}>
    <View layout={{ width: 68, height: 68, alignItems: 'center', justifyContent: 'center', marginBottom: 6 }}
      style={{ background: tone === 'muted' ? palette.card : alpha(color, 0x1c), cornerRadius: 22, cornerCurve: 'continuous' }}>
      <Icon name={icon} size={30} color={color} />
    </View>
    <T size={18} weight="semibold" align="center">{title}</T>
    {body ? <T size={14} color={palette.muted} align="center">{body}</T> : null}
    {action && onAction ? <View layout={{ paddingTop: 8 }}><Pill primary title={action} onTap={onAction} /></View> : null}
  </Appear>
}

/** Small capitalized heading over a group, with an optional action at the end. */
export function SectionTitle({ title, action, onAction, count }: { title: string; action?: string; onAction?: () => void; count?: number }) {
  const palette = usePalette()
  return <View layout={{ flexDirection: 'row', alignItems: 'center', paddingHorizontal: 6, minHeight: 32, gap: 8 }}>
    <T size={13} weight="semibold" color={palette.muted}>{title}</T>
    {count !== undefined ? <View layout={{ paddingHorizontal: 7, height: 18, justifyContent: 'center' }} style={{ background: palette.hover, cornerRadius: 9 }}>
      <T size={11} weight="semibold" color={palette.muted}>{String(count)}</T>
    </View> : null}
    <View layout={{ flex: 1 }} />
    {action && onAction ? <Press onTap={onAction} layout={{ minHeight: 32, paddingHorizontal: 6 }}>
      <T size={13} weight="medium" color={palette.accent}>{action}</T>
    </Press> : null}
  </View>
}

/** A row of choices where one is on, like iOS's segmented control. */
export function Segmented<Id extends string>({ options, value, onChange }: {
  options: { id: Id; label: string; icon?: IconName }[]; value: Id; onChange: (id: Id) => void
}) {
  const palette = usePalette()
  return <View layout={{ flexDirection: 'row', padding: 3, gap: 3 }} style={{ background: palette.hover, cornerRadius: 12 }}>
    {options.map(option => {
      const on = option.id === value
      return <Press key={option.id} onTap={() => onChange(option.id)} radius={9} shrink={0.98}
        background={on ? (palette.dark ? palette.faint : palette.bg) : undefined}
        layout={{ flex: 1, minHeight: 32, height: 32, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 6 }}>
        {option.icon ? <Icon name={option.icon} size={14} color={on ? palette.ink : palette.muted} /> : null}
        <T size={13} weight={on ? 'semibold' : 'medium'} color={on ? palette.ink : palette.muted}>{option.label}</T>
      </Press>
    })}
  </View>
}

/** A rounded search box with a clear button. */
export function SearchField({ placeholder, onChange, inputRef, value }: {
  placeholder: string; onChange: (text: string) => void; inputRef?: React.RefObject<TextInputRef | null>; value: string
}) {
  const palette = usePalette()
  const own = useRef<TextInputRef>(null)
  const input = inputRef ?? own
  return <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, height: 42, paddingLeft: 12, paddingRight: 4 }}
    style={{ background: palette.hover, cornerRadius: 13, cornerCurve: 'continuous' }}>
    <Icon name="search" size={17} color={palette.muted} />
    <TextInput ref={input} placeholder={placeholder} layout={{ flex: 1, height: 40 }}
      onTextChanged={change => onChange(change.text)} />
    {value ? <Press onTap={() => { input.current?.setText(''); onChange('') }} radius={16} layout={{ width: 34, minHeight: 34, alignItems: 'center' }}>
      <View layout={{ width: 18, height: 18, alignItems: 'center', justifyContent: 'center' }} style={{ background: palette.faint, cornerRadius: 9 }}>
        <Icon name="close" size={11} color={palette.bg} />
      </View>
    </Press> : null}
  </View>
}

/**
 * Swipe from the left edge to go back, as in every iOS app: the page follows
 * the finger on the native side (no React renders per frame), then either
 * slides away and goes back, or springs home.
 */
export function EdgeSwipe({ onBack, children, enabled = true }: { onBack: () => void; children: ReactNode; enabled?: boolean }) {
  const page = useNativeRef()
  const { width } = useScreenSize()
  const latest = useRef({ onBack, width })
  latest.current = { onBack, width }
  const gestures = useMemo(() => {
    const pan = new PanGestureRecognizer()
    pan.maximumNumberOfTouches = 1
    pan.onPan = (recognizer, view) => {
      const target = page.current
      if (!target) return
      const w = latest.current.width || 400
      const x = Math.max(0, recognizer.translation(view).x)
      try {
        if (recognizer.state === GestureRecognizerState.Changed) {
          target.setTranslation(x, 0, 0)
          target.opacity = 1 - (x / w) * 0.35
        } else if (recognizer.state === GestureRecognizerState.Ended || recognizer.state === GestureRecognizerState.Cancelled) {
          const velocity = recognizer.velocity(view).x
          if (recognizer.state === GestureRecognizerState.Ended && (x > w * 0.33 || velocity > 700)) {
            target.animate(0.2, AnimationCurve.EaseOut, () => { target.setTranslation(w, 0, 0); target.opacity = 0.5 }).startAnimation()
            setTimeout(() => latest.current.onBack(), 180)
          } else {
            target.animateSpring(0.42, 0.86, () => { target.setTranslation(0, 0, 0); target.opacity = 1 }).startAnimation()
          }
        }
      } catch { /* the page went away */ }
    }
    return [pan]
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  return <View layout={{ flex: 1 }}>
    <View ref={page.bind} layout={{ flex: 1 }}>{children}</View>
    {enabled && <View gestureRecognizers={gestures} layout={{ position: 'absolute', left: 0, top: 0, bottom: 0, width: 20 }} />}
  </View>
}

/** Bytes as "4.2 KB". */
export function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10240 ? 1 : 0)} KB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`
}
