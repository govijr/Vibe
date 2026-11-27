// A pretend gx window you can click around in.
import { useEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { AGENTS, CONTENTS, HISTORY, INITIAL_CHANGES, THEMES, TREE, type Change, type Effect, type FileNode, type Palette } from './data'
import { Branch, Chevron, Clock, Close, FileIcon, Folder, SplitH, SplitV, TerminalIcon } from './icons'
import { Pane, type PaneCommand } from './Pane'
import { caret, cx, link, menu, menuFoot, menuHead, menuSep, mono, pad, row, statusColor, tick, add as addCls, del as delCls, field } from './ui'

type Side = null | 'changes' | 'files' | 'history'
type PaletteItem = { label: string; hint?: string; run: () => void }

function usePrefersDark() {
  const [dark, setDark] = useState(() => matchMedia('(prefers-color-scheme: dark)').matches)
  useEffect(() => {
    const m = matchMedia('(prefers-color-scheme: dark)')
    const f = () => setDark(m.matches)
    m.addEventListener('change', f)
    return () => m.removeEventListener('change', f)
  }, [])
  return dark
}

function vars(p: Palette): CSSProperties {
  // Like gx's theme.rs: every grey sits somewhere between background and text.
  const mix = (n: number) => `color-mix(in srgb, ${p.fg} ${n}%, ${p.bg})`
  return {
    '--g-bg': p.bg,
    '--g-fg': p.fg,
    '--g-accent': p.accent,
    '--g-body': mix(85),
    '--g-muted': mix(55),
    '--g-faint': mix(32),
    '--g-line': mix(10),
    '--g-hover': mix(6),
    '--g-panel': mix(3),
    '--g-menu': `color-mix(in srgb, ${p.fg} 4%, ${p.bg})`,
  } as CSSProperties
}

export default function Demo({ siteDark }: { siteDark: boolean | null }) {
  const sysDark = usePrefersDark()
  const [themeId, setThemeId] = useState('system')
  const [agent, setAgent] = useState('fx')
  const [model, setModel] = useState('auto')
  const [side, setSide] = useState<Side>(null)
  const [openFile, setOpenFile] = useState<string | null>(null)
  const [expanded, setExpanded] = useState<Set<string>>(new Set(['src', 'src/components']))
  const [changes, setChanges] = useState<Change[]>(INITIAL_CHANGES)
  const [message, setMessage] = useState('')
  const [tasks, setTasks] = useState<string[]>(['fix-signup'])
  const [branch, setBranch] = useState('main')
  const [switcher, setSwitcher] = useState(false)
  const [palette, setPalette] = useState<{ q: string; sel: number } | null>(null)
  const [settings, setSettings] = useState(false)
  const [picker, setPicker] = useState<number | null>(null)
  const [split, setSplit] = useState<null | 'v' | 'h'>(null)
  const [focus, setFocus] = useState(0)
  const [titles, setTitles] = useState<(string | null)[]>([null, null])
  const [busy, setBusy] = useState([false, false])
  const [commands, setCommands] = useState<(PaneCommand | null)[]>([null, null])
  const [toast, setToast] = useState<string | null>(null)
  const [narrow, setNarrow] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const n = useRef(0)

  const sysTheme = (siteDark ?? sysDark) ? THEMES[2] : THEMES[1]
  const theme = themeId === 'system' ? sysTheme : THEMES.find((t) => t.id === themeId)!
  const style = useMemo(() => vars(theme.palette!), [theme])
  const agentName = AGENTS.find((a) => a.id === agent)!.name

  useEffect(() => {
    const el = root.current
    if (!el) return
    const ro = new ResizeObserver(() => setNarrow(el.clientWidth < 720))
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  useEffect(() => {
    if (!toast) return
    const t = setTimeout(() => setToast(null), 2600)
    return () => clearTimeout(t)
  }, [toast])

  const send = (type: PaneCommand['type'], arg?: string, pane = focus) =>
    setCommands((c) => c.map((x, i) => (i === pane ? { n: ++n.current, type, arg } : x)))

  function closeMenus() {
    setSwitcher(false)
    setPicker(null)
    setPalette(null)
    setSettings(false)
  }

  function toggleSide(s: Exclude<Side, null>) {
    setSide((cur) => (cur === s ? null : s))
    setOpenFile(null)
  }

  function onEffect(e: Effect) {
    if (e.kind !== 'change') return
    setChanges((cs) => {
      const i = cs.findIndex((c) => c.path === e.change.path)
      if (i < 0) return [...cs, e.change]
      return cs.map((c, j) => (j === i ? { ...c, add: c.add + e.change.add, del: c.del + e.change.del } : c))
    })
  }

  function commit() {
    if (!changes.length) return
    const msg = message.trim() || (titles[focus] ?? 'Update files')
    setToast(`Committed ${changes.length} file${changes.length > 1 ? 's' : ''} to ${branch}: “${msg}”`)
    setChanges([])
    setMessage('')
  }

  function newTask() {
    const name = `task-${tasks.length + 1}`
    setTasks((t) => [...t, name])
    setBranch(`gx/${name}`)
    setSwitcher(false)
    send('clear')
    setToast(`New worktree on gx/${name}. Its agent can't step on main.`)
  }

  // ---------- ⌘K palette ----------
  const items: PaletteItem[] = [
    { label: 'New conversation', hint: '⌘N', run: () => send('clear') },
    { label: 'Toggle terminal', run: () => send('terminal') },
    { label: 'Toggle browser', run: () => send('browser') },
    { label: 'Run project', run: () => send('run') },
    { label: 'Source control', run: () => setSide('changes') },
    { label: 'Files', run: () => setSide('files') },
    { label: 'Conversation history', run: () => setSide('history') },
    { label: split ? 'Close split' : 'Split side by side', run: () => setSplit(split ? null : 'v') },
    { label: 'Switch appearance', run: () => setThemeId(THEMES[(THEMES.findIndex((t) => t.id === themeId) + 1) % THEMES.length].id) },
    { label: 'Settings', hint: '⌘,', run: () => setSettings(true) },
    ...HISTORY.filter((h) => h.script).map((h) => ({ label: h.title, hint: h.when, run: () => send('load', h.script!) })),
  ]
  const shown = palette ? items.filter((i) => i.label.toLowerCase().includes(palette.q.toLowerCase())) : []

  useEffect(() => {
    function key(e: KeyboardEvent) {
      const el = root.current
      if (!el) return
      const inside = el.contains(document.activeElement) || el.matches(':hover')
      if (!inside) return
      const mod = e.metaKey || e.ctrlKey
      if (mod && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setPalette((p) => (p ? null : { q: '', sel: 0 }))
        setSettings(false)
      } else if (mod && e.key === ',') {
        e.preventDefault()
        setSettings((s) => !s)
        setPalette(null)
      } else if (e.key === 'Escape') {
        closeMenus()
      }
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  }, [])

  const pickerMenu = (
    <div className={cx(menu, 'absolute right-2 bottom-[calc(100%+6px)] w-[220px]')} onMouseDown={(e) => e.stopPropagation()}>
      <div className={menuHead}>Agent</div>
      {AGENTS.map((a) => (
        <button
          key={a.id}
          className={row(a.id === agent)}
          onClick={() => {
            setAgent(a.id)
            setModel(a.models[0])
          }}
        >
          {a.name}
          {a.id === agent && <span className={tick}>✓</span>}
        </button>
      ))}
      <div className={menuSep} />
      {AGENTS.find((a) => a.id === agent)!.models.map((m) => (
        <button
          key={m}
          className={row(m === model)}
          onClick={() => {
            setModel(m)
            setPicker(null)
          }}
        >
          {m === 'auto' || m === 'default' ? 'Default (recommended)' : m}
          {m === model && <span className={tick}>✓</span>}
        </button>
      ))}
    </div>
  )

  const paneCount = split ? 2 : 1
  const title = titles[focus]
  const tool = (on = false) => cx('relative grid h-6 w-[26px] place-items-center rounded-md hover:bg-g-hover hover:text-g-fg', on && 'bg-g-hover text-g-fg')
  const sideRow = 'flex w-full min-w-0 items-center gap-[7px] rounded-md py-1 pr-1.5 text-left text-[12.5px] whitespace-nowrap hover:bg-g-hover'
  const closeBtn = 'grid size-5 place-items-center rounded-[5px] text-g-muted hover:bg-g-hover'
  const sideList = 'flex-1 overflow-y-auto px-2 pb-3 [scrollbar-width:thin]'
  const swRow = (sel: boolean) => cx(row(sel), 'flex-col items-start gap-0 pl-[22px]')
  const overlay = 'absolute inset-0 z-30 flex items-start justify-center bg-[color-mix(in_srgb,var(--g-bg)_35%,transparent)] pt-[60px] animate-[g-fade_0.1s]'

  return (
    <div
      className={cx(
        'group/win relative isolate flex flex-col overflow-hidden rounded-xl border border-g-line bg-g-bg text-left font-sans text-[13px] leading-[1.55] text-g-body transition-colors duration-250',
        'shadow-[0_0_0_0.5px_rgba(0,0,0,0.25),0_30px_80px_-30px_rgba(0,0,0,0.45),0_12px_24px_-12px_rgba(0,0,0,0.2)]',
        'motion-reduce:**:animate-none! motion-reduce:**:transition-none!',
        narrow ? 'h-[560px]' : 'h-[620px]',
      )}
      data-narrow={narrow || undefined}
      ref={root}
      style={style}
      onMouseDown={() => setPicker(null)}
    >
      {/* ---------- title bar ---------- */}
      <div className="relative flex h-[38px] flex-none items-center pr-2.5 pl-3">
        <div className="flex gap-2" aria-hidden="true">
          <i className="block size-3 rounded-full bg-[#ff5f57]" />
          <i className="block size-3 rounded-full bg-[#febc2e]" />
          <i className="block size-3 rounded-full bg-[#28c840]" />
        </div>
        <button
          className={cx(
            'absolute left-1/2 max-w-[46%] -translate-x-1/2 truncate rounded-md px-2 py-[3px] text-g-muted hover:bg-g-hover',
            'group-data-[narrow]/win:max-w-[40%]',
            switcher && 'bg-g-hover',
          )}
          onMouseDown={(e) => e.stopPropagation()}
          onClick={() => {
            setSwitcher((s) => !s)
            setPalette(null)
          }}
        >
          <span className="text-g-fg">my-app</span>
          {branch !== 'main' && <span> · {branch}</span>}
          {title && !narrow && <span> · {title}</span>} <span className={caret}>⌄</span>
        </button>
        <div className="ml-auto flex items-center gap-0.5 text-g-muted">
          <button className={tool(side === 'files')} onClick={() => toggleSide('files')} title="Files" aria-label="Files">
            <Folder />
          </button>
          <button className={tool(side === 'changes')} onClick={() => toggleSide('changes')} title="Source control" aria-label="Source control">
            <Branch />
            {changes.length > 0 && <span className="absolute top-[3px] right-1 size-[5px] rounded-full bg-g-accent" />}
          </button>
          <button className={tool()} onClick={() => send('terminal')} title="Terminal" aria-label="Terminal">
            <TerminalIcon />
          </button>
          <button className={tool(side === 'history')} onClick={() => toggleSide('history')} title="Conversations" aria-label="Conversations">
            <Clock />
          </button>
          {!narrow && (
            <>
              <span className="mx-1 h-3.5 w-px bg-g-line" />
              <button className={tool(split === 'v')} onClick={() => setSplit((s) => (s === 'v' ? null : 'v'))} title="Split side by side" aria-label="Split side by side">
                <SplitV />
              </button>
              <button className={tool(split === 'h')} onClick={() => setSplit((s) => (s === 'h' ? null : 'h'))} title="Split stacked" aria-label="Split stacked">
                <SplitH />
              </button>
            </>
          )}
        </div>
      </div>

      {/* ---------- body ---------- */}
      <div className="flex min-h-0 flex-1">
        <div className={cx('flex min-w-0 flex-1 *:not-first:border-g-line', split === 'h' ? 'flex-col *:not-first:border-t' : '*:not-first:border-l')}>
          {Array.from({ length: paneCount }, (_, i) => (
            <Pane
              key={i}
              agent={agentName}
              model={model}
              branch={branch}
              project="my-app"
              focused={paneCount > 1 && focus === i}
              compact={paneCount > 1 && split === 'h'}
              onFocus={() => setFocus(i)}
              onEffect={onEffect}
              onTitle={(t) => setTitles((ts) => ts.map((x, j) => (j === i ? t : x)))}
              onBusy={(b) => setBusy((bs) => bs.map((x, j) => (j === i ? b : x)))}
              command={commands[i]}
              pickerOpen={picker === i}
              onOpenPicker={() => setPicker((p) => (p === i ? null : i))}
              picker={pickerMenu}
            />
          ))}
        </div>

        {side && (
          <aside
            className={cx(
              'flex min-w-0 flex-[0_0_300px] flex-col border-l border-g-line animate-[g-slide_0.18s_ease-out]',
              'group-data-[narrow]/win:absolute group-data-[narrow]/win:inset-x-0 group-data-[narrow]/win:top-[38px] group-data-[narrow]/win:bottom-0 group-data-[narrow]/win:z-15 group-data-[narrow]/win:border-l-0 group-data-[narrow]/win:bg-g-bg',
            )}
          >
            {side === 'history' ? (
              <>
                <div className="flex flex-none items-center gap-3.5 pt-2.5 pr-3 pb-2 pl-3.5 text-[12.5px]">
                  <b className="font-semibold text-g-fg">Conversations</b>
                  <span className="flex-1 text-right text-[11.5px] text-g-faint">
                    Search ⌘K · <a className={link} onClick={() => send('clear')}>New</a>
                  </span>
                  <button className={closeBtn} aria-label="Close panel" onClick={() => setSide(null)}>
                    <Close />
                  </button>
                </div>
                <div className={sideList}>
                  {HISTORY.map((h) => (
                    <button
                      key={h.title}
                      className="flex w-full flex-col items-start rounded-[7px] px-2 py-[7px] text-left text-[12.5px] text-g-fg hover:bg-g-hover"
                      onClick={() => {
                        if (h.script) send('load', h.script)
                        else setToast('Only the first three are scripted in this demo.')
                      }}
                    >
                      <span>{h.title}</span>
                      <span className="text-[11px] text-g-faint">my-app · {h.when}</span>
                    </button>
                  ))}
                </div>
              </>
            ) : (
              <>
                <div className="flex flex-none items-center gap-3.5 pt-2.5 pr-3 pb-2 pl-3.5 text-[12.5px]">
                  <button className={side === 'changes' ? 'font-semibold text-g-fg' : 'text-g-muted'} onClick={() => { setSide('changes'); setOpenFile(null) }}>
                    Changes <span className="text-g-faint">{changes.length}</span>
                  </button>
                  <button className={side === 'files' ? 'font-semibold text-g-fg' : 'text-g-muted'} onClick={() => setSide('files')}>
                    Files
                  </button>
                  <span className="flex-1" />
                  <button className={closeBtn} aria-label="Close panel" onClick={() => setSide(null)}>
                    <Close />
                  </button>
                </div>
                {side === 'changes' ? (
                  <div className={sideList}>
                    <input
                      className={cx('w-full rounded-[7px] bg-g-hover px-2.5 py-[7px] text-[12.5px]', field)}
                      placeholder={`Message (↵ to commit on "${branch}")`}
                      value={message}
                      onChange={(e) => setMessage(e.target.value)}
                      onKeyDown={(e) => e.key === 'Enter' && commit()}
                    />
                    <button
                      className="mt-[7px] mb-2.5 w-full rounded-[7px] bg-g-accent py-1.5 font-medium text-white transition-opacity disabled:cursor-default disabled:opacity-40"
                      disabled={!changes.length}
                      onClick={commit}
                    >
                      ✓ Commit
                    </button>
                    <div className="flex items-center gap-1.5 p-1 text-xs text-g-body">
                      <Chevron open /> Changes <span className="ml-auto text-g-faint">{changes.length}</span>
                    </div>
                    {changes.length === 0 && <div className={cx('text-g-faint', pad)}>Nothing to commit. Ask the agent to change something.</div>}
                    {changes.map((c) => (
                      <button key={c.path} className={cx(sideRow, 'pl-[18px]')} onClick={() => { setSide('files'); setOpenFile(c.path) }}>
                        <FileIcon name={c.path} />
                        <span className="text-g-fg">{c.path.split('/').pop()}</span>
                        {c.add > 0 && <span className={addCls}>+{c.add}</span>}
                        {c.del > 0 && <span className={delCls}>−{c.del}</span>}
                        <span className="min-w-0 truncate text-[11px] text-g-faint">{c.path.split('/').slice(0, -1).join('/')}</span>
                        <span className={cx('ml-auto flex-none text-[10.5px] font-semibold', statusColor[c.status])}>{c.status}</span>
                      </button>
                    ))}
                  </div>
                ) : openFile ? (
                  <div className={sideList}>
                    <button
                      className="flex w-full items-center gap-1.5 overflow-hidden rounded-md px-1.5 py-1 text-left text-xs whitespace-nowrap text-g-muted hover:bg-g-hover"
                      onClick={() => setOpenFile(null)}
                    >
                      ← <FileIcon name={openFile} /> {openFile}
                    </button>
                    <pre className="mt-1.5 overflow-x-auto font-mono text-[11px] leading-[1.6] text-g-body">
                      {(CONTENTS[openFile] ?? '// written by the agent in this demo').split('\n').map((l, i) => (
                        <div key={i} className="whitespace-pre">
                          <span className="inline-block w-[26px] pr-2.5 text-right text-g-faint select-none">{i + 1}</span>
                          {l}
                        </div>
                      ))}
                    </pre>
                  </div>
                ) : (
                  <div className={sideList}>
                    <Tree nodes={TREE} prefix="" expanded={expanded} changed={new Map(changes.map((c) => [c.path, c.status]))} onToggle={(p) => setExpanded((s) => { const n = new Set(s); if (n.has(p)) n.delete(p); else n.add(p); return n })} onOpen={setOpenFile} />
                  </div>
                )}
              </>
            )}
          </aside>
        )}
      </div>

      {/* ---------- overlays ---------- */}
      {switcher && (
        <div className={cx(menu, 'absolute top-[34px] left-1/2 w-[min(400px,calc(100%-24px))] -translate-x-1/2')} onMouseDown={(e) => e.stopPropagation()}>
          <div className="flex items-baseline gap-2 px-2 pt-2 pb-1 text-xs">
            <b className="font-semibold text-g-fg">my-app</b> <span className="text-g-faint">~/code/my-app</span>
            <a className={cx(link, 'ml-auto text-[11.5px]')} onClick={newTask}>+ New task</a>
          </div>
          <button className={swRow(branch === 'main')} onClick={() => { setBranch('main'); setSwitcher(false) }}>
            <span>Main</span>
            <span className="text-[11px] text-g-faint">main · main checkout</span>
          </button>
          {tasks.map((t) => (
            <button key={t} className={swRow(branch === `gx/${t}`)} onClick={() => { setBranch(`gx/${t}`); setSwitcher(false) }}>
              <span>{t}</span>
              <span className="text-[11px] text-g-faint">gx/{t} · worktree</span>
            </button>
          ))}
          <div className="flex items-baseline gap-2 px-2 pt-2 pb-1 text-xs">
            <b className="font-semibold text-g-fg">api</b> <span className="text-g-faint">~/code/api</span>
          </div>
          <button className={swRow(false)} onClick={() => setToast('Only my-app is set up in this demo.')}>
            <span>Main</span>
            <span className="text-[11px] text-g-faint">main · main checkout</span>
          </button>
          <div className={menuFoot}>
            Tasks run side by side, each on its own branch
            {branch !== 'main' && (
              <a
                className={link}
                onClick={() => {
                  setToast(`Merged ${branch} into main.`)
                  setTasks((ts) => ts.filter((t) => `gx/${t}` !== branch))
                  setBranch('main')
                  setSwitcher(false)
                }}
              >
                Merge {branch}
              </a>
            )}
          </div>
        </div>
      )}

      {palette && (
        <div className={overlay} onMouseDown={() => setPalette(null)}>
          <div className={cx(menu, 'w-[min(460px,calc(100%-24px))] p-1.5')} onMouseDown={(e) => e.stopPropagation()}>
            <input
              className={cx('mb-1 w-full border-b border-g-line px-2.5 pt-2 pb-2.5 text-sm', field)}
              autoFocus
              placeholder="Search conversations and actions"
              value={palette.q}
              onChange={(e) => setPalette({ q: e.target.value, sel: 0 })}
              onKeyDown={(e) => {
                if (e.key === 'ArrowDown') { e.preventDefault(); setPalette({ ...palette, sel: Math.min(palette.sel + 1, shown.length - 1) }) }
                if (e.key === 'ArrowUp') { e.preventDefault(); setPalette({ ...palette, sel: Math.max(palette.sel - 1, 0) }) }
                if (e.key === 'Enter' && shown[palette.sel]) { shown[palette.sel].run(); setPalette(null) }
              }}
            />
            <div className="max-h-[300px] overflow-y-auto">
              {shown.map((it, i) => (
                <button key={it.label} className={cx(row(i === palette.sel), 'justify-between')} onMouseEnter={() => setPalette({ ...palette, sel: i })} onClick={() => { it.run(); setPalette(null) }}>
                  <span>{it.label}</span>
                  {it.hint && <span className="text-g-faint">{it.hint}</span>}
                </button>
              ))}
              {shown.length === 0 && <div className={cx('text-g-faint', pad)}>Nothing matches.</div>}
            </div>
          </div>
        </div>
      )}

      {settings && (
        <div className={overlay} onMouseDown={() => setSettings(false)}>
          <div className={cx(menu, 'max-h-[calc(100%-80px)] w-[min(480px,calc(100%-24px))] overflow-y-auto px-2.5 pt-1.5 pb-3')} onMouseDown={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between px-2 pt-1.5 pb-1 text-g-fg">
              <b>Settings</b>
              <button className="grid text-g-muted" aria-label="Close settings" onClick={() => setSettings(false)}>
                <Close />
              </button>
            </div>
            <div className={menuHead}>Theme</div>
            <div className="grid grid-cols-[repeat(auto-fill,minmax(78px,1fr))] gap-1.5 px-1.5 pt-0.5 pb-2.5">
              {THEMES.map((t) => {
                const p = t.palette ?? sysTheme.palette!
                const sel = t.id === themeId
                return (
                  <button
                    key={t.id}
                    className={cx('flex flex-col items-center gap-1 rounded-lg px-0.5 py-1.5 text-[11px] hover:bg-g-hover', sel ? 'bg-g-hover text-g-fg' : 'text-g-muted')}
                    onClick={() => setThemeId(t.id)}
                  >
                    <span
                      className={cx('relative grid h-[34px] w-[52px] place-items-center rounded-[7px] border text-xs font-semibold', sel && 'outline-2 outline-offset-1 outline-g-accent')}
                      style={{ background: p.bg, color: p.fg, borderColor: `color-mix(in srgb, ${p.fg} 15%, ${p.bg})` }}
                    >
                      Aa<i className="absolute right-[5px] bottom-[5px] size-[7px] rounded-full" style={{ background: p.accent }} />
                    </span>
                    {t.name}
                  </button>
                )
              })}
            </div>
            <div className={menuHead}>Agent</div>
            <div className="flex flex-wrap gap-1.5 px-1.5 pt-0.5 pb-2.5">
              {AGENTS.map((a) => (
                <button
                  key={a.id}
                  className={cx('rounded-full border px-2.5 py-1 text-xs', a.id === agent ? 'border-g-accent text-g-fg' : 'border-g-line')}
                  onClick={() => { setAgent(a.id); setModel(a.models[0]) }}
                >
                  {a.name}
                </button>
              ))}
            </div>
            <div className={menuHead}>Tools</div>
            <div className={cx(pad, 'text-g-muted')}>
              MCP servers from <span className={mono}>~/.gx/mcp.json</span> go to every agent. Project servers stay off until you allow them.
            </div>
          </div>
        </div>
      )}

      {toast && (
        <div className="absolute bottom-[46px] left-1/2 z-40 max-w-[calc(100%-32px)] -translate-x-1/2 rounded-[9px] bg-g-fg px-3.5 py-[7px] text-[12.5px] text-g-bg shadow-[0_10px_30px_-10px_rgba(0,0,0,0.4)] animate-[g-fade_0.15s]">
          {toast}
        </div>
      )}
      {busy.some(Boolean) && <span className="sr-only" aria-live="polite" />}
    </div>
  )
}

function Tree({ nodes, prefix, expanded, changed, onToggle, onOpen, depth = 0 }: { nodes: FileNode[]; prefix: string; expanded: Set<string>; changed: Map<string, string>; onToggle: (p: string) => void; onOpen: (p: string) => void; depth?: number }) {
  const treeRow = 'flex w-full min-w-0 items-center gap-[7px] rounded-md py-1 pr-1.5 text-left text-[12.5px] whitespace-nowrap text-g-body hover:bg-g-hover [&_svg]:flex-none [&_svg]:text-g-faint'
  return (
    <>
      {nodes.map((node) => {
        const path = prefix + node.name
        const pad = { paddingLeft: 10 + depth * 14 }
        if (node.children) {
          const open = expanded.has(path)
          const dirty = [...changed.keys()].some((k) => k.startsWith(path + '/'))
          return (
            <div key={path}>
              <button className={treeRow} style={pad} onClick={() => onToggle(path)}>
                <Chevron open={open} /> <span>{node.name}</span>
                {dirty && <span className="ml-auto size-[5px] rounded-full bg-g-mod" />}
              </button>
              {open && <Tree nodes={node.children} prefix={path + '/'} expanded={expanded} changed={changed} onToggle={onToggle} onOpen={onOpen} depth={depth + 1} />}
            </div>
          )
        }
        const st = changed.get(path)
        return (
          <button key={path} className={treeRow} style={{ ...pad, paddingLeft: pad.paddingLeft + 13 }} onClick={() => onOpen(path)}>
            <FileIcon name={node.name} /> <span className={st ? statusColor[st] : undefined}>{node.name}</span>
            {st && <span className={cx('ml-auto flex-none text-[10.5px] font-semibold', statusColor[st])}>{st}</span>}
          </button>
        )
      })}
    </>
  )
}
