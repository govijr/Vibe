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
import { Icon, plain, Press, T, useScreenSize, type IconName, type MenuSection } from './ui'
import mono from './assets/fonts/JetBrainsMono-Regular.ttf'
import monoBold from './assets/fonts/JetBrainsMono-Bold.ttf'

const FONT = 12.5
/** JetBrains Mono advances 600/1000 em. */
const lineFor = (size: number) => Math.round(size * 1.28)
const PAD = 12
const BG = 0x0a0a0bff
const FG = 0xe6e6e6ff
const MUTED = 0x8e8e93ff
const KEY_BG = 0x1f1f22ff
const GREEN = 0x5fd38dff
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

  // The grid fills what the header, key strip, input and keyboard leave.
  const [fontSize, setFontSize] = useState(() => { try { return Number(VibeStore.read('terminal-font') ?? FONT) || FONT } catch { return FONT } })
  const setFont = (next: number) => {
    const value = Math.max(9, Math.min(18, next))
    setFontSize(value)
    try { VibeStore.write('terminal-font', String(value)) } catch { /* memory only */ }
  }
  const cell = fontSize * 0.6
  const lineHeight = lineFor(fontSize)
  const cols = Math.max(20, Math.floor((width - PAD * 2) / cell))
  const chrome = 58 + 46 + 64 + 4
  const rows = Math.max(6, Math.floor((height - top - bottom - keyboard - chrome) / lineHeight))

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
  const latest = useRef({ screen: current, arrow, offset, lineHeight, mode: 'line' as 'line' | 'keys', focusLine: () => {} })
  const gestures = useMemo(() => {
    const tap = new TapGestureRecognizer()
    tap.onTap = () => latest.current.mode === 'keys' ? focusKeyboard() : latest.current.focusLine()
    const pan = new PanGestureRecognizer()
    pan.onPan = (recognizer, view) => {
      const { screen, arrow, offset } = latest.current
      if (recognizer.state === GestureRecognizerState.Began) {
        scrollBase.current = offset
        steps.current = 0
        return
      }
      if (recognizer.state !== GestureRecognizerState.Changed) return
      const lines = Math.round(recognizer.translation(view).y / latest.current.lineHeight)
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
        detail: item.running ? 'Running' : `Exited${item.exit_code === null ? '' : ` ${item.exit_code}`}`,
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

  const compose = () => onAsk('Send to terminal', 'A command, or several lines', 'Run', text => {
    const lines = plain(text).replace(/\r?\n/g, '\r')
    track(lines + '\r')
    send(lines + '\r')
  }, true)

  // Line mode: a normal field that runs its line on Return, for shells.
  // Keys mode: every key goes straight through, for vim, top, less and prompts.
  // Full-screen programs switch to keys by themselves.
  const [chosenMode, setChosenMode] = useState<'line' | 'keys'>()
  const mode = chosenMode ?? (current?.alt ? 'keys' : 'line')
  const field = useRef<TextInputRef>(null)
  const [draft, setDraft] = useState('')
  const run = (command: string) => {
    const text = plain(command)
    track(text + '\r')
    send(text + '\r')
    field.current?.setText('')
    setDraft('')
  }
  const lineEdit = useCallback((edit: TextInputEdit) => {
    const next = plain(edit.proposedText)
    if (!next.includes('\n')) { setDraft(next); return next }
    // Return runs the line, an empty one included (it answers prompts).
    const line = next.replace(/\n[\s\S]*$/, '')
    setTimeout(() => run(line), 0)
    return ''
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [send, track])
  const focusLine = () => {
    field.current?.focus()
    try { VibeStore.rawKeyboard() } catch { /* an older native build */ }
  }

  const more = () => onMenu([
    {
      items: [
        { label: 'New terminal', icon: 'plus', onPick: () => void open() },
        { label: 'Send several lines…', icon: 'paste', detail: 'Paste a script or a block of commands', onPick: compose },
        { label: mode === 'line' ? 'Type keys directly' : 'Type whole lines', icon: mode === 'line' ? 'keyboard' : 'enter',
          detail: mode === 'line' ? 'For vim, top and interactive prompts' : 'A field that runs on Return', onPick: () => setChosenMode(mode === 'line' ? 'keys' : 'line') },
      ],
    },
    {
      title: 'Send', items: ([
        ['Interrupt', '\x03', 'Ctrl-C'], ['End of input', '\x04', 'Ctrl-D'], ['Suspend', '\x1a', 'Ctrl-Z'],
        ['Clear screen', '\x0c', 'Ctrl-L'], ['Search history', '\x12', 'Ctrl-R'],
      ] as const).map(([label, data, detail]) => ({ label, detail, onPick: () => { track(data); send(data) } })),
    },
    {
      title: 'Text size', items: [
        { label: 'Smaller', icon: 'chevronDown', detail: `${fontSize - 1} pt`, onPick: () => setFont(fontSize - 1) },
        { label: 'Larger', icon: 'chevronUp', detail: `${fontSize + 1} pt`, onPick: () => setFont(fontSize + 1) },
      ],
    },
    { items: [{ label: 'Close terminal', icon: 'close', danger: true, onPick: () => void close() }] },
  ])

  latest.current = { screen: current, arrow, offset, lineHeight, mode, focusLine }
  const title = current?.title || shell?.title || 'Terminal'
  const status = !shell ? 'Starting…' : current && !current.running ? 'Exited' : project.label ?? project.name
  return <View layout={{ flex: 1 }} style={{ background: BG }}>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 10, height: 58 }}>
      <RoundKey icon="chevronLeft" onTap={onBack} />
      <Press onTap={switcher} radius={12} layout={{ flex: 1, alignItems: 'center', paddingHorizontal: 6 }}>
        <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, maxWidth: '100%' }}>
          <View layout={{ width: 7, height: 7 }} style={{ background: current?.running === false ? MUTED : GREEN, cornerRadius: 3.5 }} />
          <View layout={{ flexShrink: 1 }}><T size={15} weight="semibold" color={FG} lines={1}>{title}</T></View>
          <Icon name="chevronDown" size={11} color={MUTED} />
        </View>
        <T size={12} color={MUTED} lines={1}>{`${status}${(shells?.length ?? 0) > 1 ? ` · ${shells!.length} terminals` : ''}`}</T>
      </Press>
      <RoundKey icon="plus" onTap={() => void open()} />
      <RoundKey icon="more" onTap={more} />
    </View>

    <View gestureRecognizers={gestures} layout={{ flex: 1, paddingHorizontal: PAD, paddingTop: 4, overflow: 'hidden' }}>
      {current?.lines.map((runs, row) => <Row key={row} runs={runs} size={fontSize} />)}
      {current?.cursor.visible && current.running && <View layout={{
        position: 'absolute', left: PAD + current.cursor.col * cell, top: 4 + current.cursor.row * lineHeight, width: cell, height: lineHeight,
        borderWidth: focused ? 0 : 1,
      }} style={{ background: focused ? 0x5fd38dc0 : undefined, borderColor: 0x5fd38dff, cornerRadius: 1.5 }} />}
      {!shell && <View layout={{ paddingTop: 12, flexDirection: 'row', gap: 8, alignItems: 'center' }}>
        <T size={13} color={MUTED}>{shells ? 'Starting a shell…' : 'Connecting…'}</T>
      </View>}
      {current && !current.running && <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingTop: 12 }}>
        <T size={13} color={MUTED}>{`Shell exited${current.exit_code === null ? '' : ` with ${current.exit_code}`}.`}</T>
        <Press onTap={() => void open()} radius={15} background={GREEN} layout={{ minHeight: 30, paddingHorizontal: 14 }}>
          <T size={13} weight="semibold" color={BG}>New shell</T>
        </Press>
      </View>}
      {offset > 0 && <View layout={{ position: 'absolute', right: 12, bottom: 10 }}>
        <Press onTap={() => setOffset(0)} radius={16} background={KEY_BG} layout={{ minHeight: 32, paddingHorizontal: 12, flexDirection: 'row', gap: 6, alignItems: 'center' }}>
          <Icon name="arrowDown" size={14} color={FG} />
          <T size={12} weight="medium" color={FG}>{`${offset} lines up`}</T>
        </Press>
      </View>}
    </View>
    <TextInput ref={input} multiline defaultValue={SENTINEL} onBeforeTextChange={before}
      layout={{ position: 'absolute', left: 0, bottom: 0, width: 4, height: 4 }} style={{ opacity: 0.01 }} />

    {/* One strip of help above the input: recent commands for lines, keys for programs. */}
    <ScrollView showsHorizontalScrollIndicator={false} showsVerticalScrollIndicator={false} layout={{ flex: 0, height: 46 }}>
      <ScrollViewContent layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 10, height: 46 }}>
        {mode === 'line'
          ? <>
            <Chip label="↑" onTap={() => arrow('A')} />
            <Chip label="tab" onTap={() => send('\t')} />
            <Chip label="^C" onTap={() => { track('\x03'); send('\x03') }} />
            {history.length
              ? history.slice(0, 12).map(command => <Chip key={command} label={command} mono onTap={() => run(command)} />)
              : <View layout={{ paddingHorizontal: 6 }}><T size={12} color={MUTED}>Commands you run show up here</T></View>}
          </>
          : <>
            <Chip label="esc" onTap={() => send('\x1b')} />
            <Chip label="tab" onTap={() => type('\t')} />
            <Chip label="ctrl" active={mods.ctrl} onTap={() => toggle('ctrl')} />
            <Chip label="alt" active={mods.alt} onTap={() => toggle('alt')} />
            <Chip label="←" onTap={() => arrow('D')} />
            <Chip label="↓" onTap={() => arrow('B')} />
            <Chip label="↑" onTap={() => arrow('A')} />
            <Chip label="→" onTap={() => arrow('C')} />
            <Chip label="^C" onTap={() => send('\x03')} />
            <Chip label="^D" onTap={() => send('\x04')} />
            {['|', '~', '/', '-', '_', ':', '$', '>', '*'].map(key => <Chip key={key} label={key} mono onTap={() => type(key)} />)}
          </>}
      </ScrollViewContent>
    </ScrollView>

    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 10, paddingBottom: 8, paddingTop: 2 }}>
      <RoundKey icon={mode === 'line' ? 'keyboard' : 'enter'} onTap={() => setChosenMode(mode === 'line' ? 'keys' : 'line')} />
      {mode === 'line'
        ? <View layout={{ flex: 1, flexDirection: 'row', alignItems: 'center', minHeight: 46, paddingLeft: 14, paddingRight: 4, gap: 6 }}
          style={{ background: KEY_BG, cornerRadius: 23 }}>
          <T size={15} weight="semibold" color={GREEN}>›</T>
          <TextInput ref={field} multiline placeholder="Run a command" onBeforeTextChange={lineEdit}
            layout={{ flex: 1, minHeight: 40, maxHeight: 96, paddingVertical: 9 }} />
          <Press onTap={() => draft.trim() ? run(draft) : focusLine()} radius={19} background={draft.trim() ? GREEN : undefined}
            layout={{ width: 38, minHeight: 38, height: 38, alignItems: 'center' }}>
            <Icon name="enter" size={18} color={draft.trim() ? BG : MUTED} />
          </Press>
        </View>
        : <Press onTap={focusKeyboard} radius={23} background={focused ? GREEN : KEY_BG}
          layout={{ flex: 1, minHeight: 46, height: 46, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8 }}>
          <Icon name="keyboard" size={18} color={focused ? BG : FG} />
          <T size={14} weight="semibold" color={focused ? BG : FG}>{focused ? 'Hide keyboard' : 'Type into the program'}</T>
        </Press>}
      <RoundKey icon="stop" onTap={() => { track('\x03'); send('\x03') }} />
    </View>
  </View>
}

/** One screen row as runs of styled text. */
const Row = memo(function Row({ runs, size }: { runs: Run[]; size: number }) {
  const line = lineFor(size)
  return <View layout={{ flexDirection: 'row', height: line }}>
    {runs.map((run, index) => <View key={index} layout={{ height: line, justifyContent: 'center' }}
      style={{ background: run.bg === null ? undefined : color(run.bg, BG) }}>
      <Text font={run.f & 1 ? monoBold : mono} fontSize={size} numberOfLines={1} ellipsizeMode="clip"
        color={color(run.fg, (run.f & 2) ? 0xe6e6e699 : FG, (run.f & 2) !== 0)}>{run.t}</Text>
    </View>)}
  </View>
}, (a, b) => a.size === b.size && JSON.stringify(a.runs) === JSON.stringify(b.runs))

/** A round dark key, for the header and the input row. */
function RoundKey({ icon, onTap, active }: { icon: IconName; onTap: () => void; active?: boolean }) {
  return <Press onTap={onTap} radius={21} background={active ? GREEN : KEY_BG}
    layout={{ width: 42, minHeight: 42, height: 42, alignItems: 'center' }}>
    <Icon name={icon} size={19} color={active ? BG : FG} />
  </Press>
}

/** A key or recent command in the strip above the input. */
function Chip({ label, onTap, active, mono: monospace }: { label: string; onTap: () => void; active?: boolean; mono?: boolean }) {
  return <Press onTap={onTap} radius={10} background={active ? GREEN : KEY_BG}
    layout={{ minWidth: 40, minHeight: 34, height: 34, paddingHorizontal: 11, alignItems: 'center', maxWidth: 220 }}>
    {monospace
      ? <Text font={mono} fontSize={13} color={active ? BG : FG} numberOfLines={1}>{label}</Text>
      : <T size={14} weight="medium" color={active ? BG : FG} lines={1}>{label}</T>}
  </Press>
}
