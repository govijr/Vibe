// One conversation: the transcript, the prompt box, and the terminals and
// browser that belong to it. In gx every conversation keeps its own.
import { Fragment, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { COMMANDS, CONTENTS, FALLBACK, FILE_LIST, SCRIPTS, type Effect, type Script, type Step } from './data'
import { Arrow, Check, Close, FileIcon, Globe, Reload } from './icons'
import { add, caret, cx, del, field, menu, menuFoot, menuHead, mono, row } from './ui'

export type PaneCommand = { n: number; type: 'terminal' | 'browser' | 'clear' | 'load' | 'ask' | 'run'; arg?: string }

type Turn = {
  prompt: string
  steps: { step: Step; done: boolean }[]
  reply: string
  shown: number
  diff?: Script['diff']
  done: boolean
}

type TermLine = { text: string; kind?: 'cmd' | 'ok' | 'err' | 'dim' }
type TermTab = { id: string; name: string; lines: TermLine[] }

type Props = {
  agent: string
  model: string
  branch: string
  project: string
  focused: boolean
  compact: boolean
  onFocus: () => void
  onEffect: (e: Effect) => void
  onTitle: (title: string | null) => void
  onBusy: (busy: boolean) => void
  command: PaneCommand | null
  onOpenPicker: () => void
  pickerOpen: boolean
  picker: ReactNode
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

export function Pane(props: Props) {
  const { agent, model, focused, compact } = props
  const [turns, setTurns] = useState<Turn[]>([])
  const [text, setText] = useState('')
  const [sel, setSel] = useState(0)
  const [busy, setBusy] = useState(false)
  const [termOpen, setTermOpen] = useState(false)
  const [tabs, setTabs] = useState<TermTab[]>([{ id: 'zsh', name: 'zsh', lines: [] }])
  const [tab, setTab] = useState('zsh')
  const [browser, setBrowser] = useState<{ url: string; clicked: number } | null>(null)
  const [running, setRunning] = useState(false)
  const token = useRef(0)
  const scroller = useRef<HTMLDivElement>(null)
  const input = useRef<HTMLTextAreaElement>(null)

  // ---------- completions ----------
  const slash = text.startsWith('/') && !text.includes(' ') ? COMMANDS.filter((c) => c.name.startsWith(text.toLowerCase())) : null
  const atMatch = /(^|\s)@([\w./-]*)$/.exec(text)
  const files = atMatch ? FILE_LIST.filter((f) => f.toLowerCase().includes(atMatch[2].toLowerCase())).slice(0, 6) : null
  const choices = slash?.length ? slash.map((c) => ({ label: c.name, detail: c.detail })) : files?.length ? files.map((f) => ({ label: f, detail: '' })) : null

  useEffect(() => setSel(0), [text])

  useEffect(() => {
    props.onBusy(busy)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [busy])

  useEffect(() => {
    const el = scroller.current
    if (el) el.scrollTop = el.scrollHeight
  }, [turns])

  function accept(i: number) {
    if (!choices) return
    const c = choices[i]
    if (slash) {
      if (c.label === '/clear') {
        clear()
        setText('')
      } else setText(c.label + ' ')
    } else if (atMatch) {
      setText(text.slice(0, atMatch.index + atMatch[1].length) + '@' + c.label + ' ')
    }
    input.current?.focus()
  }

  function clear() {
    token.current++
    setTurns([])
    setBusy(false)
    props.onTitle(null)
  }

  // ---------- terminal ----------
  function print(id: string, lines: TermLine[]) {
    setTabs((ts) => ts.map((t) => (t.id === id ? { ...t, lines: [...t.lines, ...lines].slice(-200) } : t)))
  }

  function ensureTab(id: string, name: string) {
    setTabs((ts) => (ts.some((t) => t.id === id) ? ts : [...ts, { id, name, lines: [] }]))
    setTab(id)
    setTermOpen(true)
  }

  function startRun() {
    if (running) {
      setRunning(false)
      print('dev', [{ text: '^C', kind: 'dim' }])
      return
    }
    setRunning(true)
    ensureTab('dev', 'dev')
    print('dev', [
      { text: '$ npm run dev', kind: 'cmd' },
      { text: '  VITE v6.0.0  ready in 212 ms', kind: 'ok' },
      { text: '  ➜  Local:   http://localhost:5173/' },
    ])
    setTimeout(() => setBrowser({ url: 'localhost:5173', clicked: 0 }), 450)
  }

  function shell(cmd: string) {
    const out: TermLine[] = [{ text: `${props.project} % ${cmd}`, kind: 'cmd' }]
    const [name, ...args] = cmd.trim().split(/\s+/)
    const arg = args.join(' ')
    switch (name) {
      case '':
        break
      case 'help':
        out.push({ text: 'try: ls, pwd, git status, git branch, cat <file>, npm run dev, npm test, clear', kind: 'dim' })
        break
      case 'ls':
        out.push({ text: 'README.md  index.html  package.json  public  src  vite.config.ts' })
        break
      case 'pwd':
        out.push({ text: `~/code/${props.project}` })
        break
      case 'whoami':
        out.push({ text: 'you' })
        break
      case 'date':
        out.push({ text: new Date().toString() })
        break
      case 'echo':
        out.push({ text: arg })
        break
      case 'clear':
        setTabs((ts) => ts.map((t) => (t.id === tab ? { ...t, lines: [] } : t)))
        return
      case 'cat': {
        const c = CONTENTS[arg] ?? CONTENTS[FILE_LIST.find((f) => f.endsWith('/' + arg)) ?? '']
        if (c) c.split('\n').forEach((l) => out.push({ text: l }))
        else out.push({ text: `cat: ${arg || '?'}: No such file or directory`, kind: 'err' })
        break
      }
      case 'git':
        if (args[0] === 'status') out.push({ text: `On branch ${props.branch}` }, { text: 'Changes not staged for commit:', kind: 'dim' }, { text: '\tmodified:   README.md', kind: 'err' })
        else if (args[0] === 'branch') out.push({ text: `* ${props.branch}`, kind: 'ok' }, { text: '  gx/fix-signup' })
        else if (args[0] === 'log') out.push({ text: 'a1c3e9f (HEAD) Add waitlist form' }, { text: '7d02b11 Initial commit' })
        else out.push({ text: 'try git status, git branch or git log', kind: 'dim' })
        break
      case 'npm':
        if (arg.startsWith('run dev')) {
          print(tab, out)
          startRun()
          return
        }
        if (arg.startsWith('test') || arg === 't') out.push({ text: ' ✓ SignupForm.test.tsx (4)', kind: 'ok' }, { text: ' Tests  4 passed', kind: 'ok' })
        else out.push({ text: 'try npm run dev or npm test', kind: 'dim' })
        break
      case 'sudo':
        out.push({ text: 'nice try', kind: 'dim' })
        break
      default:
        out.push({ text: `zsh: command not found: ${name}`, kind: 'err' })
    }
    print(tab, out)
  }

  // ---------- the agent ----------
  async function ask(prompt: string, instant = false) {
    const script = SCRIPTS.find((s) => s.match.test(prompt))
    const plan = script ?? { ...FALLBACK, title: prompt.slice(0, 40), diff: undefined }
    const me = ++token.current
    const live = () => token.current === me
    if (turns.length === 0) props.onTitle(script?.title ?? (prompt.length > 34 ? prompt.slice(0, 34) + '…' : prompt))
    setTurns((t) => [...t, { prompt, steps: [], reply: plan.reply, shown: 0, diff: plan.diff, done: false }])
    const update = (f: (t: Turn) => Turn) => setTurns((ts) => ts.map((t, i) => (i === ts.length - 1 ? f(t) : t)))
    setBusy(true)
    for (const { step, effects } of plan.steps as { step: Step; effects?: Effect[] }[]) {
      if (!instant) await sleep(260)
      if (!live()) return
      update((t) => ({ ...t, steps: [...t.steps, { step, done: false }] }))
      if (!instant) await sleep(520 + Math.random() * 380)
      if (!live()) return
      update((t) => ({ ...t, steps: t.steps.map((s, i) => (i === t.steps.length - 1 ? { ...s, done: true } : s)) }))
      for (const e of effects ?? []) {
        if (e.kind === 'browser') setBrowser((b) => ({ url: e.url, clicked: e.click ? (b?.clicked ?? 0) + 1 : 0 }))
        else if (e.kind === 'terminal') {
          ensureTab('agent', 'agent')
          print('agent', e.lines.map((l, i) => ({ text: l, kind: i === 0 ? 'cmd' : l.includes('✓') ? 'ok' : undefined })))
        } else props.onEffect(e)
      }
    }
    const words = plan.reply.split(/(\s+)/)
    if (instant) update((t) => ({ ...t, shown: t.reply.length }))
    else
      for (let i = 0; i < words.length; i += 2) {
        await sleep(28)
        if (!live()) return
        const n = words.slice(0, i + 2).join('').length
        update((t) => ({ ...t, shown: n }))
      }
    update((t) => ({ ...t, done: true }))
    setBusy(false)
  }

  function submit() {
    const p = text.trim()
    if (!p || busy) return
    if (p === '/clear') return clear(), setText('')
    setText('')
    ask(p)
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (choices) {
      if (e.key === 'ArrowDown') return e.preventDefault(), setSel((s) => (s + 1) % choices.length)
      if (e.key === 'ArrowUp') return e.preventDefault(), setSel((s) => (s - 1 + choices.length) % choices.length)
      if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey)) return e.preventDefault(), accept(sel)
      if (e.key === 'Escape') return e.preventDefault(), setText(text + ' ')
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.altKey) {
      e.preventDefault()
      submit()
    }
  }

  // ---------- commands from the window (palette, history, menus) ----------
  useEffect(() => {
    const c = props.command
    if (!c) return
    if (c.type === 'terminal') setTermOpen((o) => !o)
    else if (c.type === 'browser') setBrowser((b) => (b ? null : { url: 'localhost:5173', clicked: 0 }))
    else if (c.type === 'clear') clear()
    else if (c.type === 'run') startRun()
    else if (c.type === 'ask' && c.arg) {
      if (!busy) ask(c.arg)
    } else if (c.type === 'load' && c.arg) {
      const s = SCRIPTS.find((x) => x.id === c.arg)
      clear()
      if (s) setTimeout(() => ask(s.suggestion, true), 0)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.command?.n])

  const agentName = agent
  const empty = turns.length === 0
  const term = tabs.find((t) => t.id === tab) ?? tabs[0]

  return (
    <div
      className={cx('flex min-h-0 min-w-0 flex-1 flex-col', focused && 'shadow-[inset_0_2px_0_-0.5px_color-mix(in_srgb,var(--g-accent)_70%,transparent)]')}
      onMouseDown={props.onFocus}
    >
      <div className="flex min-h-0 flex-1 group-data-[narrow]/win:flex-col">
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex-1 overflow-y-auto [scrollbar-width:thin]" ref={scroller}>
            <div className={cx('mx-auto max-w-[560px] px-6 pb-6 group-data-[narrow]/win:px-4 group-data-[narrow]/win:pt-[22px] group-data-[narrow]/win:pb-4', compact ? 'pt-4' : 'pt-9')}>
              {empty ? (
                <div className={cx('group-data-[narrow]/win:pt-4', compact ? 'pt-1' : 'pt-11')}>
                  <div className="mb-3.5 font-medium text-g-body">
                    {props.project} <span className="ml-1 font-normal text-g-faint">⌘O</span>
                  </div>
                </div>
              ) : (
                turns.map((t, i) => <TurnView key={i} turn={t} />)
              )}
              <div className={cx('relative', empty ? 'mt-0' : 'mt-[18px]')}>
                <textarea
                  className={cx('block max-h-[9em] min-h-[1.5em] w-full resize-none border-l-2 border-g-accent pl-[9px] text-[15px] leading-[1.5] caret-g-accent [field-sizing:content]', field)}
                  ref={input}
                  rows={1}
                  value={text}
                  placeholder={busy ? `${agentName} is working…` : empty ? `What should ${agentName} do?` : 'Reply…'}
                  onChange={(e) => setText(e.target.value)}
                  onKeyDown={onKey}
                  aria-label="Prompt"
                  spellCheck={false}
                />
                {choices && (
                  <div className={cx(menu, 'absolute inset-x-0 top-[calc(100%+8px)]')}>
                    <div className={menuHead}>{slash ? 'Commands' : 'Files'}</div>
                    {choices.map((c, i) => (
                      <button key={c.label} className={cx(row(i === sel), slash && 'flex-col items-start gap-0')} onMouseEnter={() => setSel(i)} onClick={() => accept(i)}>
                        {slash ? (
                          <>
                            <span className={mono}>{c.label}</span>
                            <span className="min-w-0 truncate text-[11.5px] text-g-muted">{c.detail}</span>
                          </>
                        ) : (
                          <>
                            <FileIcon name={c.label} />
                            <span>{c.label.split('/').pop()}</span>
                            <span className="min-w-0 truncate text-[11.5px] text-g-muted">{c.label.split('/').slice(0, -1).join('/')}</span>
                          </>
                        )}
                      </button>
                    ))}
                    <div className={menuFoot}>↑↓ to choose · tab or enter to {slash ? 'use' : 'attach'} · esc to close</div>
                  </div>
                )}
              </div>
              {empty && !compact && (
                <div className="mt-[26px] flex flex-col items-start gap-1">
                  {SCRIPTS.map((s) => (
                    <button
                      key={s.id}
                      className="-ml-2 rounded-md px-2 py-1 text-left text-g-muted transition-colors duration-100 hover:bg-g-hover hover:text-g-fg"
                      onClick={() => ask(s.suggestion)}
                    >
                      <span className="text-g-faint">→ </span>
                      {s.suggestion}
                    </button>
                  ))}
                  <div className="mt-2.5 text-xs text-g-faint">
                    or type <span className={mono}>/</span> for commands, <span className={mono}>@</span> for files
                  </div>
                </div>
              )}
            </div>
          </div>
          <div className="relative flex h-[34px] flex-none items-center justify-between pr-2.5 pl-3.5 text-xs">
            <button className="-ml-1.5 rounded-md px-1.5 py-[3px] text-g-fg hover:bg-g-hover" onClick={startRun}>
              {running ? '■ Stop' : '▶ Run'}
            </button>
            <div className="flex items-center gap-3">
              <span className="text-g-faint group-data-[narrow]/win:hidden">Auto</span>
              <button
                className={cx('rounded-md px-1.5 py-[3px] hover:bg-g-hover hover:text-g-fg', props.pickerOpen ? 'bg-g-hover text-g-fg' : 'text-g-muted')}
                onClick={props.onOpenPicker}
              >
                {agentName}
                {model !== 'auto' && model !== 'default' ? ` · ${model}` : ''} <span className={caret}>⌃</span>
              </button>
              {props.pickerOpen && props.picker}
            </div>
          </div>
        </div>
        {browser && (
          <BrowserPanel
            url={browser.url}
            clicked={browser.clicked}
            onNavigate={(url) => setBrowser({ url, clicked: 0 })}
            onClose={() => setBrowser(null)}
          />
        )}
      </div>
      {termOpen && (
        <div className={cx('flex flex-col border-t border-g-line bg-g-bg animate-[g-fade_0.15s]', compact ? 'flex-[0_0_110px]' : 'flex-[0_0_168px]')}>
          <div className="flex flex-none items-center gap-2.5 px-3 pt-1.5 pb-0.5 text-[11.5px]">
            <span className="text-g-faint">Terminal</span>
            {tabs.map((t) => (
              <span
                key={t.id}
                className={cx('inline-flex cursor-pointer items-center gap-[5px] rounded-[5px] px-[7px] py-px', t.id === term.id ? 'bg-g-hover text-g-fg' : 'text-g-muted')}
                onClick={() => setTab(t.id)}
              >
                {t.name}
                {tabs.length > 1 && (
                  <button
                    className="grid text-g-faint"
                    aria-label={`Close ${t.name}`}
                    onClick={(e) => {
                      e.stopPropagation()
                      if (t.id === 'dev') setRunning(false)
                      setTabs((ts) => ts.filter((x) => x.id !== t.id))
                      if (tab === t.id) setTab('zsh')
                    }}
                  >
                    <Close size={9} />
                  </button>
                )}
              </span>
            ))}
            <button
              className="text-g-faint"
              onClick={() => {
                const id = 'zsh' + Date.now()
                setTabs((ts) => [...ts, { id, name: 'zsh', lines: [] }])
                setTab(id)
              }}
              aria-label="New terminal"
            >
              +
            </button>
            <span className="flex-1" />
            <button className="text-g-faint" onClick={() => setTermOpen(false)} aria-label="Hide terminal">
              ⌄
            </button>
          </div>
          <Terminal key={term.id} lines={term.lines} prompt={`${props.project} %`} onRun={shell} readOnly={term.id !== 'zsh' && !term.id.startsWith('zsh')} />
        </div>
      )}
    </div>
  )
}

const LINE: Record<NonNullable<TermLine['kind']>, string> = { cmd: 'text-g-fg', ok: 'text-g-add', err: 'text-g-del', dim: 'text-g-faint' }

function Terminal({ lines, prompt, onRun, readOnly }: { lines: TermLine[]; prompt: string; onRun: (c: string) => void; readOnly: boolean }) {
  const [v, setV] = useState('')
  const [hist, setHist] = useState<string[]>([])
  const [hi, setHi] = useState(-1)
  const box = useRef<HTMLDivElement>(null)
  const inp = useRef<HTMLInputElement>(null)
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight
  }, [lines])
  return (
    <div
      className="flex-1 cursor-text overflow-y-auto px-3 pt-1 pb-2 font-mono text-[11.5px] leading-[1.55] break-all whitespace-pre-wrap text-g-body"
      ref={box}
      onClick={() => inp.current?.focus()}
    >
      {lines.length === 0 && !readOnly && <div className={LINE.dim}>type help to see what this pretend shell knows</div>}
      {lines.map((l, i) => (
        <div key={i} className={l.kind ? LINE[l.kind] : undefined}>
          {l.text || ' '}
        </div>
      ))}
      {!readOnly && (
        <div className="flex gap-[7px]">
          <span>{prompt}</span>
          <input
            className="min-w-0 flex-1 text-g-fg caret-g-fg outline-none"
            ref={inp}
            value={v}
            onChange={(e) => setV(e.target.value)}
            spellCheck={false}
            aria-label="Terminal input"
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                onRun(v)
                if (v.trim()) setHist((h) => [v, ...h])
                setHi(-1)
                setV('')
              } else if (e.key === 'ArrowUp' && hist.length) {
                e.preventDefault()
                const n = Math.min(hi + 1, hist.length - 1)
                setHi(n)
                setV(hist[n])
              } else if (e.key === 'ArrowDown') {
                e.preventDefault()
                const n = hi - 1
                setHi(n)
                setV(n >= 0 ? hist[n] : '')
              }
            }}
          />
        </div>
      )}
    </div>
  )
}

function TurnView({ turn }: { turn: Turn }) {
  const working = !turn.done && turn.shown === 0
  return (
    <div className="mb-[26px]">
      <div className="mb-3 border-l-2 border-g-line pl-[11px] text-sm font-medium text-g-fg">{turn.prompt}</div>
      {turn.steps.length > 0 && (
        <div className="mb-3 flex flex-col gap-[3px] text-[12.5px]">
          {turn.steps.map((s, i) => (
            <div key={i} className="flex min-w-0 items-baseline gap-[7px] text-g-muted animate-[g-fade_0.18s_ease-out]">
              <span className={cx('inline-grid w-[13px] flex-none place-items-center self-center', s.done ? 'text-g-add' : 'text-g-faint')}>
                {s.done ? <Check /> : <span className="block size-[9px] rounded-full border-[1.5px] border-g-line border-t-g-accent animate-[g-spin_0.7s_linear_infinite]" />}
              </span>
              <span className="font-medium text-g-body">{s.step.label}</span>
              <span className="min-w-0 truncate font-mono text-[11.5px]">{s.step.detail}</span>
              {s.step.add ? <span className={add}>+{s.step.add}</span> : null}
              {s.step.del ? <span className={del}>−{s.step.del}</span> : null}
            </div>
          ))}
        </div>
      )}
      {working && turn.steps.every((s) => s.done) && <div className="text-[12.5px] text-g-faint animate-[g-pulse_1.2s_ease-in-out_infinite]">Thinking</div>}
      {turn.shown > 0 && (
        <div className="text-sm leading-[1.65] text-g-body [&_code]:rounded [&_code]:border-0 [&_code]:bg-g-hover [&_code]:px-[5px] [&_code]:py-px [&_code]:text-g-fg [&_strong]:font-semibold [&_strong]:text-g-fg">
          <Md text={turn.reply.slice(0, turn.shown)} />
          {!turn.done && <span className="ml-0.5 inline-block h-3.5 w-[7px] rounded-[1px] bg-g-accent align-[-2px] animate-[g-pulse_0.9s_steps(1)_infinite]" />}
        </div>
      )}
      {turn.done && turn.diff && (
        <div className="mt-3.5 overflow-hidden rounded-lg border border-g-line animate-[g-fade_0.2s_ease-out]">
          <div className="flex items-center gap-[7px] border-b border-g-line bg-g-panel px-2.5 py-1.5 text-xs text-g-fg">
            <FileIcon name={turn.diff.path} /> {turn.diff.path.split('/').pop()}
            <span className={add}>+{turn.diff.lines.filter((l) => l.t === '+').length}</span>
            <span className={del}>−{turn.diff.lines.filter((l) => l.t === '-').length}</span>
          </div>
          <pre className="m-0 overflow-x-auto py-1.5 font-mono text-[11.5px] leading-[1.6] text-g-body">
            {turn.diff.lines.map((l, i) => (
              <div
                key={i}
                className={cx(
                  'px-2.5 whitespace-pre',
                  l.t === '+' && 'bg-[color-mix(in_srgb,#34c759_12%,transparent)]',
                  l.t === '-' && 'bg-[color-mix(in_srgb,#ff3b30_10%,transparent)]',
                )}
              >
                <span className={cx('inline-block w-3.5', l.t === '+' ? 'text-g-add' : l.t === '-' ? 'text-g-del' : 'text-g-faint')}>{l.t}</span>
                {l.s}
              </div>
            ))}
          </pre>
        </div>
      )}
    </div>
  )
}

// Just enough markdown for the scripted replies: `code` and **bold**.
function Md({ text }: { text: string }) {
  const parts = text.split(/(`[^`]*`?|\*\*[^*]*(?:\*\*)?)/g)
  return (
    <>
      {parts.map((p, i) =>
        p.startsWith('`') ? (
          <code key={i}>{p.replace(/`/g, '')}</code>
        ) : p.startsWith('**') ? (
          <strong key={i}>{p.replace(/\*\*/g, '')}</strong>
        ) : (
          <Fragment key={i}>{p}</Fragment>
        ),
      )}
    </>
  )
}

function BrowserPanel({ url, clicked, onNavigate, onClose }: { url: string; clicked: number; onNavigate: (u: string) => void; onClose: () => void }) {
  const [addr, setAddr] = useState(url)
  const [sent, setSent] = useState(false)
  const [email, setEmail] = useState('')
  useEffect(() => {
    setAddr(url)
    setSent(false)
  }, [url])
  useEffect(() => {
    if (clicked) {
      setEmail('ada@example.com')
      const t = setTimeout(() => setSent(true), 500)
      return () => clearTimeout(t)
    }
  }, [clicked])
  const local = /^(https?:\/\/)?localhost:5173/.test(url)
  const barBtn = 'grid size-6 place-items-center rounded-md text-g-faint hover:bg-g-hover hover:text-g-fg'
  const h3 = 'mb-1 text-xl font-bold tracking-[-0.01em] text-[#111]'
  const p = 'mb-4 text-[#6b6b70]'
  return (
    <div
      className={cx(
        'flex min-w-0 flex-[0_0_46%] flex-col border-l border-g-line bg-g-panel animate-[g-slide_0.2s_ease-out]',
        'group-data-[narrow]/win:basis-[52%] group-data-[narrow]/win:border-t group-data-[narrow]/win:border-l-0',
      )}
    >
      <div className="flex flex-none items-center gap-1 px-2 py-[7px]">
        <button aria-label="Back" className={barBtn}>
          <Arrow />
        </button>
        <button aria-label="Reload" className={barBtn} onClick={() => setSent(false)}>
          <Reload />
        </button>
        <form
          className="flex min-w-0 flex-1 items-center gap-1.5 rounded-[7px] border border-g-line bg-g-bg px-[9px] py-[3px] text-g-faint"
          onSubmit={(e) => {
            e.preventDefault()
            onNavigate(addr.trim() || 'localhost:5173')
          }}
        >
          <Globe />
          <input className={cx('min-w-0 flex-1 text-xs', field)} value={addr} onChange={(e) => setAddr(e.target.value)} aria-label="Address" spellCheck={false} />
        </form>
        <button aria-label="Close browser" className={barBtn} onClick={onClose}>
          <Close />
        </button>
      </div>
      <div className="mx-2 mb-2 flex-1 overflow-auto rounded-lg border border-g-line bg-white text-[#1d1d1f]">
        {local ? (
          <div className="px-5 py-[18px] text-[13px]">
            <div className="mb-[22px] flex justify-between border-b border-[#eee] pb-3.5">
              <b>my-app</b>
              <span>◐</span>
            </div>
            <h3 className={h3}>Join the waitlist</h3>
            <p className={p}>Be first to try it when it opens.</p>
            <form
              className="flex max-w-[260px] flex-col gap-2"
              onSubmit={(e) => {
                e.preventDefault()
                setSent(true)
              }}
            >
              <input
                className="rounded-[7px] border border-[#ddd] px-2.5 py-[7px] text-[13px] text-[#111] outline-none placeholder:text-[#aaa]"
                placeholder="you@example.com"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
              />
              <button
                className={cx(
                  'relative rounded-[7px] bg-[#111] px-2.5 py-[7px] font-medium text-white',
                  clicked > 0 &&
                    !sent &&
                    "after:absolute after:-inset-[5px] after:rounded-[10px] after:border-2 after:border-g-accent after:content-[''] after:animate-[g-ping_0.9s_ease-out_2]",
                )}
                type="submit"
                key={clicked}
              >
                Create account
              </button>
            </form>
            {sent && <p className="mt-3.5 mb-4 text-g-add animate-[g-fade_0.2s]">✓ Check your inbox.</p>}
          </div>
        ) : (
          <div className="px-5 py-[18px] text-[13px]">
            <h3 className={h3}>Can't open {url}</h3>
            <p className={p}>
              This pretend browser only knows <a className="cursor-pointer text-[#4a6cf7] no-underline" onClick={() => onNavigate('localhost:5173')}>localhost:5173</a>. The one in gx is a real WebKit view.
            </p>
          </div>
        )}
      </div>
    </div>
  )
}
