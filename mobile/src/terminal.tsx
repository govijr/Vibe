// An interactive shell on the computer. The host runs the shell and its
// terminal emulator (`pty.*` in docs/protocol.md); this screen draws the rows
// it sends and turns keys, the key bar and the arrow pad into bytes.
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  PanGestureRecognizer, ScrollView, ScrollViewContent, TapGestureRecognizer, Text, TextInput, View,
  GestureRecognizerState, useKeyboardInset, useSafeAreaInsets,
} from 'nitro-ui-renderer'
import type { TextInputEdit, TextInputRef } from 'nitro-ui-renderer'
import { VibeStore } from 'app-vibestore'
import type { Host, Project, Run, Screen, Shell } from './host'
import type { Store } from './store'
import { useQuery } from './store'
import { Icon, IconButton, plain, Press, T, useScreenSize, type IconName, type MenuSection } from './ui'
import mono from './assets/fonts/JetBrainsMono-Regular.ttf'
import monoBold from './assets/fonts/JetBrainsMono-Bold.ttf'

const FONT = 12.5
/** JetBrains Mono advances 600/1000 em. */
const CELL = FONT * 0.6
const LINE = 16
const PAD = 12
const BG = 0x0a0a0aff
const FG = 0xe6e6e6ff
const MUTED = 0x8e8e93ff
const KEY_BG = 0x232326ff
const ACTIVE = 0x4a6cf7ff
/**
 * What the hidden field holds between keys, with the caret kept between the
 * two marks: backspace always has something to delete, and the keyboard never
 * sees the start of a sentence (which would capitalize every key).
 */
const SENTINEL = '~~'
const CARET = 1

type Mods = { ctrl: boolean; alt: boolean; shift: boolean }
const noMods: Mods = { ctrl: false, alt: false, shift: false }

const color = (rgb: number | null, fallback: number, dim = false) =>
  rgb === null ? fallback : rgb * 256 + (dim ? 0x99 : 0xff)

const message = (error: unknown) => error instanceof Error ? error.message : String(error)

function readHistory(): string[] {
  try { return JSON.parse(VibeStore.read('terminal-history') ?? '[]') as string[] } catch { return [] }
}

export function Terminal({ session, project, initialShell, onBack, onError, onMenu, onAsk }: {
  session: { api: Host; store: Store; preview?: boolean }
  project: Project
  /** A shell to show first, or 'new' to start one. */
  initialShell?: string
  onBack: () => void
  onError: (error: string) => void
  onMenu: (sections: MenuSection[]) => void
  onAsk: (title: string, placeholder: string, action: string, onSubmit: (text: string) => void, multiline?: boolean) => void
}) {
  const { api, store } = session
  const { top, bottom } = useSafeAreaInsets()
  const keyboard = useKeyboardInset()
  const { width, height } = useScreenSize()

  const { data: shells, refresh: refreshShells } = useQuery<Shell[]>(store, `ptys:${project.id}`, [`ptys:${project.id}`],
    () => api.call<Shell[]>('pty.list', { project: project.id }))
  const [selected, setSelected] = useState<string | undefined>(initialShell === 'new' ? undefined : initialShell)
  const shell = shells?.find(item => item.id === selected) ?? shells?.[shells.length - 1]
  const id = shell?.id
  const [offset, setOffset] = useState(0)
  useEffect(() => setOffset(0), [id])
  const { data: screen } = useQuery<Screen>(store, id && `pty:${id}:${offset}`, [`pty:${id}`],
    () => api.call<Screen>('pty.screen', { project: project.id, id, offset }))
  const current = screen?.id === id ? screen : undefined

  // The grid fills what the header, key bar and keyboard leave.
  const cols = Math.max(20, Math.floor((width - PAD * 2) / CELL))
  const chrome = 64 + 52 + 66
  const rows = Math.max(6, Math.floor((height - top - bottom - keyboard - chrome) / LINE))

  const opening = useRef(false)
  const open = useCallback(async () => {
    if (opening.current) return
    opening.current = true
    try {
      const started = await api.mutate<{ id: string }>('pty.open', { project: project.id, cols, rows })
      setSelected(started.id)
      await refreshShells()
    } catch (error) { onError(message(error)) } finally { opening.current = false }
  }, [api, project.id, cols, rows, refreshShells, onError])

  // Start a shell the first time, or when asked for a new one, once the screen's size is known.
  const wantsNew = useRef(initialShell === 'new')
  useEffect(() => {
    if (!shells || width <= 0) return
    if (wantsNew.current) { wantsNew.current = false; void open(); return }
    if (shells.length === 0) void open()
  }, [shells, width, open])

  useEffect(() => {
    if (!id || !width) return
    api.call('pty.resize', { project: project.id, id, cols, rows }).catch(() => {})
  }, [api, project.id, id, cols, rows, width])

  // Keys go out in order, batched while a request is in flight.
  const target = useRef<string | undefined>(id)
  target.current = id
  const pending = useRef('')
  const flying = useRef(false)
  const pump = useCallback(async () => {
    if (flying.current || !pending.current || !target.current) return
    flying.current = true
    const data = pending.current
    pending.current = ''
    try {
      await api.call('pty.input', { project: project.id, id: target.current, data })
    } catch (error) { onError(message(error)) } finally {
      flying.current = false
      void pump()
    }
  }, [api, project.id, onError])
  const send = useCallback((data: string) => {
    if (!data) return
    pending.current += data
    setOffset(0)
    void pump()
  }, [pump])

  // The line being typed, for the history list.
  const line = useRef('')
  const [history, setHistory] = useState(() => session.preview ? [] : readHistory())
  const track = useCallback((data: string) => {
    for (const ch of data) {
      if (ch === '\r') {
        const typed = line.current.trim()
        line.current = ''
        if (typed) setHistory(old => {
          const next = [typed, ...old.filter(item => item !== typed)].slice(0, 30)
          try { if (!session.preview) VibeStore.write('terminal-history', JSON.stringify(next)) } catch { /* memory only */ }
          return next
        })
      } else if (ch === '\x7f') line.current = line.current.slice(0, -1)
      else if (ch === '\x03' || ch === '\x15') line.current = ''
      else if (ch >= ' ') line.current += ch
    }
  }, [session.preview])

  const [mods, setMods] = useState<Mods>(noMods)
  const modsRef = useRef(mods)
  modsRef.current = mods
  const toggle = (key: keyof Mods) => setMods(old => ({ ...old, [key]: !old[key] }))

  /** Text typed on the keyboard or a key bar key, with the held modifiers applied once. */
  const type = useCallback((text: string) => {
    const held = modsRef.current
    let out = ''
    for (const ch of text) {
      let key = ch === '\n' ? '\r' : ch
      if (held.shift) key = key.toUpperCase()
      if (held.ctrl) {
        const code = key.toUpperCase().charCodeAt(0)
        if (code >= 64 && code <= 95) key = String.fromCharCode(code - 64)
        else if (key === ' ') key = '\0'
        else if (key === '?') key = '\x7f'
      }
      if (held.alt) key = '\x1b' + key
      out += key
    }
    if (held.ctrl || held.alt || held.shift) setMods(noMods)
    track(out)
    send(out)
  }, [send, track])

  const arrow = useCallback((direction: 'A' | 'B' | 'C' | 'D') => {
    send((screen?.app_cursor ? '\x1bO' : '\x1b[') + direction)
  }, [send, screen?.app_cursor])

  // The hidden field takes the keyboard's input and always goes back to SENTINEL.
  const input = useRef<TextInputRef>(null)
  const [focused, setFocused] = useState(false)
  const before = useCallback((edit: TextInputEdit) => {
    // The edit can land anywhere in the field, so match both ends: what's
    // left between them is what the key removed and added.
    const old = edit.text
    const next = plain(edit.proposedText)
    let start = 0
    while (start < old.length && start < next.length && old[start] === next[start]) start++
    let end = 0
    while (end < old.length - start && end < next.length - start
      && old[old.length - 1 - end] === next[next.length - 1 - end]) end++
    const removed = old.length - start - end
    if (removed > 0) send('\x7f'.repeat(removed))
    const added = next.slice(start, next.length - end)
    if (added) type(added)
    return SENTINEL
  }, [send, type])
  const focusKeyboard = () => {
    if (input.current?.isFocused) { input.current.blur(); setFocused(false); return }
    const ok = input.current?.focus() ?? false
    setFocused(ok)
    if (!ok) return
    const settle = () => {
      try {
        VibeStore.rawKeyboard()
        VibeStore.moveCaret(CARET)
      } catch { /* an older native build */ }
    }
    settle()
    // The keyboard can place the caret again once it has attached.
    setTimeout(settle, 60)
  }

  // Tap the screen for the keyboard; drag it through the scrollback (or, in
  // full-screen programs, to send up and down).
  const scrollBase = useRef(0)
  const steps = useRef(0)
  const latest = useRef({ screen: current, arrow, offset })
  latest.current = { screen: current, arrow, offset }
  const gestures = useMemo(() => {
    const tap = new TapGestureRecognizer()
    tap.onTap = () => focusKeyboard()
    const pan = new PanGestureRecognizer()
    pan.onPan = (recognizer, view) => {
      const { screen, arrow, offset } = latest.current
      if (recognizer.state === GestureRecognizerState.Began) {
        scrollBase.current = offset
        steps.current = 0
        return
      }
      if (recognizer.state !== GestureRecognizerState.Changed) return
      const lines = Math.round(recognizer.translation(view).y / LINE)
      if (screen?.alt) {
        while (steps.current < lines) { arrow('A'); steps.current++ }
        while (steps.current > lines) { arrow('B'); steps.current-- }
        return
      }
      setOffset(Math.max(0, Math.min(screen?.history ?? 0, scrollBase.current + lines)))
    }
    return [tap, pan]
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const switcher = () => onMenu([
    {
      title: project.name, items: (shells ?? []).map((item, index) => ({
        label: item.title || `Terminal ${index + 1}`, icon: 'terminal' as IconName, checked: item.id === id,
        detail: item.running ? undefined : `Exited${item.exit_code === null ? '' : ` ${item.exit_code}`}`,
        onPick: () => setSelected(item.id),
      })),
    },
    { items: [{ label: 'New terminal', icon: 'plus', onPick: () => void open() }] },
  ])

  const close = async () => {
    if (!id) return
    try {
      await api.mutate('pty.close', { project: project.id, id })
      setSelected(undefined)
      await refreshShells()
    } catch (error) { onError(message(error)) }
  }

  const more = () => onMenu([
    {
      items: [
        { label: 'New terminal', icon: 'plus', onPick: () => void open() },
        { label: 'Clear screen', detail: 'Ctrl-L', onPick: () => send('\x0c') },
        { label: 'Interrupt', detail: 'Ctrl-C', onPick: () => send('\x03') },
      ],
    },
    { items: [{ label: 'Close terminal', danger: true, onPick: () => void close() }] },
  ])

  const shortcuts = () => onMenu([{
    title: 'Send', items: ([
      ['Interrupt', '\x03', 'Ctrl-C'], ['End of input', '\x04', 'Ctrl-D'], ['Suspend', '\x1a', 'Ctrl-Z'],
      ['Clear screen', '\x0c', 'Ctrl-L'], ['Search history', '\x12', 'Ctrl-R'], ['Start of line', '\x01', 'Ctrl-A'],
      ['End of line', '\x05', 'Ctrl-E'], ['Delete word', '\x17', 'Ctrl-W'], ['Escape', '\x1b', 'Esc'],
    ] as const).map(([label, data, detail]) => ({ label, detail, onPick: () => { track(data); send(data) } })),
  }])

  const recent = () => onMenu([{
    title: 'Recent commands',
    items: history.length
      ? history.map(command => ({ label: command, onPick: () => { line.current += command; send(command) } }))
      : [{ label: 'Commands you run appear here.', onPick: () => {} }],
  }])

  const compose = () => onAsk('Send to terminal', 'A command, or several lines', 'Run', text => {
    const lines = plain(text).replace(/\r?\n/g, '\r')
    track(lines + '\r')
    send(lines + '\r')
  }, true)

  const title = current?.title || shell?.title || 'Terminal'
  return <View layout={{ flex: 1 }} style={{ background: BG }}>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 8, height: 64 }}>
      <IconButton name="chevronLeft" color={FG} onTap={onBack} />
      <View layout={{ width: 36, height: 30, alignItems: 'center', justifyContent: 'center' }}
        style={{ background: 0x2c2c30ff, cornerRadius: 8 }}>
        <Icon name="terminal" size={17} color={0x5fd38dff} />
      </View>
      <View layout={{ flex: 1 }}>
        <T size={16} weight="semibold" color={FG} lines={1}>{title}</T>
        <Press onTap={switcher} layout={{ minHeight: 20, flexDirection: 'row', alignItems: 'center', gap: 4 }}>
          <T size={13} color={MUTED} lines={1}>{project.name}</T>
          <Icon name="chevronDown" size={12} color={MUTED} />
        </Press>
      </View>
      <IconButton name="more" color={FG} onTap={more} />
    </View>

    <View gestureRecognizers={gestures} layout={{ flex: 1, paddingHorizontal: PAD, overflow: 'hidden' }}>
      {current?.lines.map((runs, row) => <Row key={row} runs={runs} />)}
      {current?.cursor.visible && current.running && <View layout={{
        position: 'absolute', left: PAD + current.cursor.col * CELL, top: current.cursor.row * LINE, width: CELL, height: LINE,
        borderWidth: focused ? 0 : 1,
      }} style={{ background: focused ? 0xe6e6e6b0 : undefined, borderColor: FG }} />}
      {!shell && <View layout={{ paddingTop: 12 }}><T size={13} color={MUTED}>{shells ? 'Starting a shell…' : 'Loading…'}</T></View>}
      {current && !current.running && <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingTop: 10 }}>
        <T size={13} color={MUTED}>{`Shell exited${current.exit_code === null ? '' : ` with ${current.exit_code}`}.`}</T>
        <Press onTap={() => void open()} radius={14} background={KEY_BG} layout={{ minHeight: 30, paddingHorizontal: 12 }}>
          <T size={13} color={FG}>New shell</T>
        </Press>
      </View>}
      {offset > 0 && <View layout={{ position: 'absolute', right: 12, bottom: 10 }}>
        <Press onTap={() => setOffset(0)} radius={14} background={KEY_BG} layout={{ minHeight: 30, paddingHorizontal: 12 }}>
          <T size={12} color={FG}>{`${offset} lines up · Back to bottom`}</T>
        </Press>
      </View>}
    </View>
    <TextInput ref={input} multiline defaultValue={SENTINEL} onBeforeTextChange={before}
      layout={{ position: 'absolute', left: 0, bottom: 0, width: 4, height: 4 }} style={{ opacity: 0.01 }} />

    <View layout={{ alignItems: 'center', height: 52, justifyContent: 'center' }}>
      <IconButton name="plus" color={FG} onTap={() => void open()} />
    </View>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 8, height: 66 }}>
      <Group>
        <Key icon="command" onTap={shortcuts} />
        <Key icon="compose" onTap={compose} />
      </Group>
      <View layout={{ flex: 1, height: 50 }} style={{ background: KEY_BG, cornerRadius: 25 }}>
        <ScrollView showsHorizontalScrollIndicator={false} showsVerticalScrollIndicator={false} layout={{ flex: 1 }}>
          <ScrollViewContent layout={{ flexDirection: 'row', alignItems: 'center', paddingHorizontal: 4, height: 50 }}>
            <Key icon="history" onTap={recent} />
            <Key icon="caret" active={mods.ctrl} onTap={() => toggle('ctrl')} />
            <Key icon="option" active={mods.alt} onTap={() => toggle('alt')} />
            <Key icon="shift" active={mods.shift} onTap={() => toggle('shift')} />
            <Key icon="tab" onTap={() => type('\t')} />
            <Key label="esc" onTap={() => send('\x1b')} />
            {['~', '/', '|', '-', '_', '`', '$', '*', '&', '>', '<', '\\', '"', "'"].map(key =>
              <Key key={key} label={key} onTap={() => type(key)} />)}
          </ScrollViewContent>
        </ScrollView>
      </View>
      <Group>
        <Pad onArrow={arrow} />
        <Key icon="keyboard" active={focused} onTap={focusKeyboard} />
      </Group>
    </View>
  </View>
}

/** One screen row as runs of styled text. */
const Row = memo(function Row({ runs }: { runs: Run[] }) {
  return <View layout={{ flexDirection: 'row', height: LINE }}>
    {runs.map((run, index) => <View key={index} layout={{ height: LINE, justifyContent: 'center' }}
      style={{ background: run.bg === null ? undefined : color(run.bg, BG) }}>
      <Text font={run.f & 1 ? monoBold : mono} fontSize={FONT} numberOfLines={1} ellipsizeMode="clip"
        color={color(run.fg, (run.f & 2) ? 0xe6e6e699 : FG, (run.f & 2) !== 0)}>{run.t}</Text>
    </View>)}
  </View>
}, (a, b) => JSON.stringify(a.runs) === JSON.stringify(b.runs))

function Group({ children }: { children: React.ReactNode }) {
  return <View layout={{ flexDirection: 'row', alignItems: 'center', height: 50, paddingHorizontal: 4 }}
    style={{ background: KEY_BG, cornerRadius: 25 }}>{children}</View>
}

function Key({ icon, label, onTap, active }: { icon?: IconName; label?: string; onTap: () => void; active?: boolean }) {
  return <Press onTap={onTap} radius={18} background={active ? ACTIVE : undefined}
    layout={{ minWidth: 40, minHeight: 40, paddingHorizontal: 6, alignItems: 'center' }}>
    {icon ? <Icon name={icon} size={20} color={FG} /> : <T size={15} color={FG}>{label ?? ''}</T>}
  </Press>
}

/** Drag on the pad for arrow keys, one per step. */
function Pad({ onArrow }: { onArrow: (direction: 'A' | 'B' | 'C' | 'D') => void }) {
  const latest = useRef(onArrow)
  latest.current = onArrow
  const sent = useRef({ x: 0, y: 0 })
  const gestures = useMemo(() => {
    const pan = new PanGestureRecognizer()
    const STEP = 14
    pan.onPan = (recognizer, view) => {
      if (recognizer.state === GestureRecognizerState.Began) { sent.current = { x: 0, y: 0 }; return }
      if (recognizer.state !== GestureRecognizerState.Changed) return
      const { x, y } = recognizer.translation(view)
      while (x - sent.current.x > STEP) { latest.current('C'); sent.current.x += STEP }
      while (sent.current.x - x > STEP) { latest.current('D'); sent.current.x -= STEP }
      while (y - sent.current.y > STEP) { latest.current('B'); sent.current.y += STEP }
      while (sent.current.y - y > STEP) { latest.current('A'); sent.current.y -= STEP }
    }
    return [pan]
  }, [])
  return <View gestureRecognizers={gestures} layout={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}>
    <Icon name="dpad" size={24} color={FG} />
  </View>
}
