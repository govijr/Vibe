import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ScrollView, ScrollViewContent, TextInput, View } from 'nitro-ui-renderer'
import type { TextInputChange, TextInputRef } from 'nitro-ui-renderer'
import { VibeStore } from 'app-vibestore'
import type { Agent, AgentConfig, Approval, Branches, Chat, ChatDetail, Choice as ConfigChoice, ConfigKind, Project, Turn } from './host'
import { useQuery } from './store'
import { accept, chatChoices, expand, fileChoices, headings, slashChoices, tokenAt, type Choice, type Mention } from './complete'
import { Markdown } from './markdown'
import { usePalette, type Palette } from './theme'
import { Appear, Chip, Dot, plain, Icon, IconButton, Link, Pill, Press, Pulse, T, type MenuSection } from './ui'
import { type Session, type Picks, message, busy } from './session'
import { useIndex, useHistory, chatKey, loadChat } from './queries'
const lists: Record<ConfigKind, 'models' | 'efforts' | 'modes'> = { model: 'models', effort: 'efforts', mode: 'modes' }

export function Conversation({
  session, project, chatId, onChat, agents, agent, onAgent, picks, onPick, projects, onOpenProject, onMenu, onAsk,
  queued, onAction, onError,
}: {
  session: Session; project: Project; chatId?: string; onChat: (id: string) => void
  agents: Agent[]; agent?: Agent; onAgent: (agent: Agent) => void
  picks: Picks; onPick: (agent: string, kind: ConfigKind, value: string) => void
  projects: Project[]; onOpenProject: (id: string) => void
  onMenu: (sections: MenuSection[]) => void
  onAsk: (title: string, placeholder: string, action: string, onSubmit: (text: string) => void) => void
  queued: Map<string, { text: string; skills: string[]; chats: string[] }>
  onAction: (name: string) => void; onError: (error: string) => void
}) {
  const palette = usePalette()
  const { api, store } = session
  const [sending, setSending] = useState(false)
  const [hasPrompt, setHasPrompt] = useState(false)
  const submitPrompt = useRef<() => void>(() => {})

  const { data: chat } = useQuery<ChatDetail>(store, chatId && chatKey(chatId), [`chat:${chatId}`],
    previous => loadChat(api, project.id, chatId!, previous))
  const current = chat?.id === chatId ? chat : undefined
  const working = busy(current)

  // A new conversation's agent starts as soon as the composer shows, so its
  // models, reasoning levels and modes are there to pick before sending.
  const [warmId, setWarmId] = useState<string>()
  useEffect(() => {
    if (chatId || !agent) return
    let live = true
    const own = picks[agent.id] ?? {}
    api.mutate<{ id: string }>('chat.warm', { project: project.id, agent: agent.id, ...own })
      .then(reply => { if (live) setWarmId(reply.id) })
      .catch(() => { /* an older host: the conversation starts on send */ })
    return () => { live = false }
    // Picks change the warm session through chat.config, not a new one.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, project.id, chatId, agent?.id])
  const { data: warmChat } = useQuery<ChatDetail>(store, !chatId && warmId ? chatKey(warmId) : undefined, [`chat:${warmId}`],
    previous => loadChat(api, project.id, warmId!, previous))
  const warm = !chatId && warmChat?.id === warmId ? warmChat : undefined

  const mutate = useCallback((method: string, args: Record<string, unknown> = {}) =>
    api.mutate<{ id: string }>(method, { project: project.id, id: chatId, ...args }), [api, project.id, chatId])

  // A new conversation's first message goes once the agent is ready.
  useEffect(() => {
    if (!chatId || !current || current.status !== 'ready') return
    const first = queued.get(chatId)
    if (!first) return
    queued.delete(chatId)
    mutate('chat.send', first).catch(error => onError(message(error)))
  }, [chatId, current, mutate, onError, queued])

  async function send(text: string, skills: string[], chats: string[]) {
    if (sending) return false
    setSending(true)
    onError('')
    try {
      if (!chatId) {
        if (!agent) throw new Error('Install an agent on your computer first.')
        const id = warmId ?? (await api.mutate<{ id: string }>('chat.start', {
          project: project.id, agent: agent.id, model: chosen('model'), effort: chosen('effort'), mode: chosen('mode'),
        })).id
        if (warm?.status === 'ready') {
          await api.mutate('chat.send', { project: project.id, id, text, skills, chats })
          store.update<ChatDetail>(chatKey(id), value => value && {
            ...value, status: 'working', turns: [...value.turns, { prompt: text }],
          })
        } else {
          // Sent once the agent is ready.
          queued.set(id, { text, skills, chats })
        }
        onChat(id)
      } else {
        await mutate('chat.send', { text, skills, chats })
        // Show the prompt at once; the change feed brings the reply.
        store.update<ChatDetail>(chatKey(chatId), value => value && {
          ...value, status: 'working', turns: [...value.turns, { prompt: text }],
        })
      }
      return true
    } catch (error) {
      onError(message(error))
      return false
    } finally {
      setSending(false)
    }
  }

  async function act(method: string, args: Record<string, unknown> = {}) {
    onError('')
    try { await mutate(method, args) } catch (error) { onError(message(error)) }
  }

  async function earlier() {
    if (!chatId || !current || current.offset === 0) return
    const start = Math.max(0, current.offset - 20)
    try {
      const older = await api.call<ChatDetail>('chat.get', { project: project.id, id: chatId, from: start })
      store.update<ChatDetail>(chatKey(chatId), value => value && {
        ...value, offset: start, turns: [...older.turns.slice(0, value.offset - start), ...value.turns],
      })
    } catch (error) { onError(message(error)) }
  }

  const agentName = chatId ? (agents.find(item => item.id === current?.agent)?.name ?? current?.agent ?? '') : agent?.name ?? 'No agent'

  // A conversation's own choices; for a new one, the agent's last known
  // choices with this phone's picks on top, sent with chat.start.
  const config: AgentConfig | undefined = (chatId ? current?.config : warm?.config ?? agent?.config) ?? undefined
  const options = (kind: ConfigKind): ConfigChoice[] => config?.[lists[kind]] ?? []
  function chosen(kind: ConfigKind): string | undefined {
    const own = chatId ? undefined : agent && picks[agent.id]?.[kind]
    if (own && options(kind).some(choice => choice.id === own)) return own
    return config?.[kind] ?? undefined
  }
  const nameOf = (kind: ConfigKind) => {
    const value = chosen(kind)
    return value ? options(kind).find(choice => choice.id === value)?.name ?? value : undefined
  }
  async function choose(kind: ConfigKind, value: string) {
    if (!chatId && agent) onPick(agent.id, kind, value)
    const id = chatId ?? (warm?.status === 'ready' ? warmId : undefined)
    if (!id) return
    onError('')
    store.update<ChatDetail>(chatKey(id), old => old && { ...old, config: { ...old.config, [kind]: value } })
    try { await api.mutate('chat.config', { project: project.id, id, kind, value }) } catch (error) {
      onError(message(error))
      void store.load(chatKey(id)).catch(() => {})
    }
  }
  const section = (kind: ConfigKind, title: string): MenuSection | undefined => options(kind).length ? {
    title, items: options(kind).map(choice => ({
      label: choice.name, detail: choice.description ?? choice.group ?? undefined, checked: choice.id === chosen(kind),
      onPick: () => void choose(kind, choice.id),
    })),
  } : undefined
  const starting = !chatId && (!warm || busy(warm))
  const modelMenu = () => onMenu([
    !chatId && agents.length ? {
      title: 'Agent', items: agents.map(item => ({ label: item.name, checked: item.id === agent?.id, onPick: () => onAgent(item) })),
    } : undefined,
    section('model', 'Model') ?? (starting ? { title: 'Model', items: [{ label: `Starting ${agentName}…`, onPick: () => {} }] } : undefined),
    section('effort', 'Reasoning'),
  ].filter((value): value is MenuSection => !!value))
  const modeMenu = () => {
    const modes = section('mode', 'Permissions')
    if (modes) onMenu([modes])
  }

  // The branch picker, as the desktop's composer has.
  const { data: branches, refresh: refreshBranches } = useQuery<Branches>(store, `git:${project.id}`, [`git:${project.id}`],
    () => api.call<Branches>('git.branches', { project: project.id }))
  async function git(method: string, args: Record<string, unknown>) {
    onError('')
    try {
      const reply = await api.mutate<{ project?: string }>(method, { project: project.id, ...args })
      if (reply.project) onOpenProject(reply.project)
      else void refreshBranches().catch(() => {})
    } catch (error) { onError(message(error)) }
  }
  const branchMenu = () => {
    if (!branches) {
      api.call<Branches>('git.branches', { project: project.id })
        .then(() => void refreshBranches().catch(() => {}))
        .catch(error => onError(message(error)))
      return
    }
    void refreshBranches().catch(() => {})
    const list = branches.branches
    onMenu([
      {
        items: [
          { label: 'New branch', icon: 'branch', onPick: () => onAsk('New branch', 'feature/name', 'Create',
            name => void git('git.switch', { branch: name, create: true })) },
          { label: 'New worktree', icon: 'plus', onPick: () => onAsk('New worktree', 'feature/name', 'Create',
            name => void git('git.worktree', { branch: name, create: true })) },
        ],
      },
      {
        items: list.map(branch => ({
          label: branch.name, checked: branch.current,
          detail: branch.worktree ? branch.worktree.split('/').slice(-2).join('/') : undefined,
          onPick: () => {
            if (branch.current) return
            if (!branch.worktree) return void git('git.switch', { branch: branch.name })
            // Already checked out in a worktree: open that one.
            const open = projects.find(item => item.branch === branch.name && item.id !== project.id)
            if (open) onOpenProject(open.id)
            else onError(`${branch.name} is checked out in ${branch.worktree}. Open it from Projects.`)
          },
        })),
      },
    ])
  }

  const footer = <View layout={{ flexDirection: 'row', alignItems: 'center', paddingHorizontal: 12, paddingVertical: 4 }}>
    <IconButton name="terminal" onTap={() => onAction('terminal')} />
    <IconButton name="folder" onTap={() => onAction('files')} />
    <IconButton name="branch" onTap={() => onAction('changes')} />
    <View layout={{ flex: 1 }} />
    {options('mode').length > 0 && <Chip label={nameOf('mode') ?? 'Mode'} onTap={modeMenu} />}
    <IconButton name="brain" onTap={modelMenu} />
    {working
      ? <IconButton name="stop" size={18} color={palette.ink} onTap={() => void act('chat.stop')} />
      : <IconButton name="arrowUp" size={22} color={hasPrompt && !sending ? palette.ink : palette.faint} onTap={() => { if (hasPrompt && !sending) submitPrompt.current() }} />}
  </View>

  const status = current ? statusLabel(current) : starting && warmId ? `Starting ${agentName}…` : ''
  const projectPickers = <View layout={{ flexDirection: 'row', alignItems: 'center', marginLeft: -6 }}>
    <View layout={{ flexShrink: 1 }}><Chip icon="folder" label={project.name} onTap={() => onAction('projects')} /></View>
    {branches?.repo !== false && <View layout={{ flexShrink: 1 }}>
      <Chip icon="branch" label={branches ? branches.current ?? 'detached' : 'branch'} chevron="down" onTap={branchMenu} />
    </View>}
  </View>
  const composer = <Composer session={session} project={project} chat={current}
    placeholder={chatId ? 'Ask a follow-up' : `What should ${agentName} do?`} docked={!!chatId}
    bottom={status ? <View layout={{ flex: 1 }}><T size={12} color={palette.muted} lines={1}>{status}</T></View> : undefined}
    onSend={send} onAction={onAction} onHasPrompt={setHasPrompt} submitRef={submitPrompt} />

  const turns = current?.turns ?? []
  const first = current?.offset ?? 0
  return <View layout={{ flex: 1 }}>
    <ScrollView layout={{ flex: 1 }}>
      <ScrollViewContent layout={{ paddingHorizontal: 20, paddingTop: chatId ? 12 : 56, paddingBottom: 28, gap: 30 }}>
        {!chatId && <View layout={{ gap: 12 }}>{projectPickers}{composer}</View>}
        {first > 0 && <Link title="Earlier messages" onTap={() => void earlier()} />}
        {chatId && !current && <T size={14} color={palette.muted}>Loading…</T>}
        {turns.map((turn, index) => <Appear key={first + index}>
          <TurnView turn={turn} palette={palette} live={working && index === turns.length - 1} />
        </Appear>)}
        {current?.error ? <T size={13} color={palette.danger}>{current.error}</T> : null}
        {current?.pending_approvals.map(ask =>
          <ApprovalCard key={ask.id} ask={ask} onChoose={option => void act('chat.approve', {
            approval: ask.id, option, turn: ask.turn, item: ask.item,
          })} />)}
        {current && (current.status === 'archived' || current.status === 'failed') && current.session &&
          <View layout={{ flexDirection: 'row' }}><Pill title="Reopen session" onTap={() => void act('chat.reopen')} /></View>}
      </ScrollViewContent>
    </ScrollView>
    {chatId && <View layout={{ paddingHorizontal: 16, paddingTop: 8 }} style={{ background: palette.bg }}>
      {composer}
    </View>}
    {footer}
  </View>
}

/**
 * The prompt box, with compact `@` and `/` suggestions inline below the input,
 * matched on the phone against the cached index.
 */
function Composer({ session, project, chat, placeholder, docked, top, bottom, onSend, onAction, onHasPrompt, submitRef }: {
  session: Session; project: Project; chat?: ChatDetail; placeholder: string
  docked?: boolean; top?: React.ReactNode; bottom?: React.ReactNode
  onSend: (text: string, skills: string[], chats: string[]) => Promise<boolean>
  onAction: (name: string) => void; onHasPrompt: (value: boolean) => void
  submitRef: React.MutableRefObject<() => void>
}) {
  const palette = usePalette()
  const input = useRef<TextInputRef>(null)
  const [text, setText] = useState('')
  const [cursor, setCursor] = useState(0)
  const [fileTokens, setFileTokens] = useState<string[]>([])
  const mentions = useRef<Mention[]>([])
  const token = useMemo(() => tokenAt(text, cursor), [text, cursor])
  // Load the index and past chats as soon as the composer is used.
  const { data: index } = useIndex(session, token ? project.id : undefined)
  const { data: history } = useHistory(session, token?.trigger === 'file' ? project.id : undefined)

  const choices: Choice[] = useMemo(() => {
    if (!token) return []
    const query = text.slice(token.start + 1, cursor)
    if (token.trigger === 'slash') return slashChoices(chat?.commands ?? [], index, query)
    // The phone's list scrolls, so it offers more than the desktop's popover.
    return [...fileChoices(index?.files ?? [], query, { files: 40, folders: 8 }), ...chatChoices(history ?? [], query, chat?.session)]
  }, [token, text, cursor, chat?.commands, chat?.session, index, history])

  const changed = (change: TextInputChange) => {
    setText(change.text)
    setCursor(change.selectedTextRange?.end ?? change.text.length)
  }

  useEffect(() => {
    // Native layout settles after the selection event.
    const timer = setTimeout(() => {
      try { VibeStore.highlightFiles(JSON.stringify(fileTokens.filter(token => text.includes(token)))) } catch { /* older native build */ }
    }, 20)
    return () => clearTimeout(timer)
  }, [text, fileTokens])

  function pick(choice: Choice) {
    if (!token) return
    if (choice.kind === 'action') {
      const next = accept(text, token, choice).text
      input.current?.setText(next)
      setText(next)
      setCursor(next.length)
      onAction(choice.insert)
      return
    }
    const result = accept(text, token, choice)
    if (choice.kind === 'file' || choice.kind === 'folder') {
      const fileToken = `@${choice.insert}${choice.kind === 'folder' ? '/' : ''}`
      setFileTokens(old => [...old.filter(item => result.text.includes(item)), fileToken])
    }
    if (result.mention) mentions.current.push(result.mention)
    const caretOffset = result.text.length - text.slice(token.end).replace(/^\s+/, '').length
    input.current?.setText(result.text)
    try { VibeStore.moveCaret(caretOffset) } catch { /* An older native build preserves its selection. */ }
    setText(result.text)
    setCursor(caretOffset)
  }

  async function submit() {
    const typed = plain(text).trim()
    if (!typed) return
    const { text: prompt, skills, chats } = expand(typed, mentions.current)
    if (await onSend(prompt, skills, chats)) {
      mentions.current = []
      setFileTokens([])
      input.current?.setText('')
      setText('')
      setCursor(0)
    }
  }

  const hasText = text.trim().length > 0
  submitRef.current = () => { void submit() }
  useEffect(() => { onHasPrompt(hasText); return () => onHasPrompt(false) }, [hasText, onHasPrompt])
  // A full-width list on a soft surface, like the desktop's borderless popovers
  // but sized for a thumb: it scrolls, and each file shows its folder.
  const ROW = 44, HEAD = 28, PAD = 6
  let heading = ''
  let groups = 0
  const rows = choices.map((choice, position) => {
    const group = headings[choice.kind === 'folder' ? 'file' : choice.kind]
    const title = group !== heading ? (heading = group) : ''
    if (title) groups++
    const icon = choice.kind === 'folder' ? 'folder' : choice.kind === 'file' ? 'file' : choice.kind === 'chat' ? 'history' : 'terminal'
    return <View key={`${choice.kind}:${choice.insert}:${position}`}>
      {title ? <View layout={{ height: HEAD, justifyContent: 'flex-end', paddingHorizontal: 14, paddingBottom: 4 }}>
        <T size={12} weight="medium" color={palette.muted}>{title}</T>
      </View> : null}
      <Press onTap={() => pick(choice)} radius={10}
        layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, height: ROW, minHeight: ROW, paddingHorizontal: 14 }}>
        <Icon name={icon} size={16} />
        <View layout={{ flexShrink: 0, maxWidth: '70%' }}><T size={15} lines={1} color={palette.ink}>{choice.label}</T></View>
        <View layout={{ flex: 1 }}>{choice.detail ? <T size={13} lines={1} color={palette.muted}>{choice.detail}</T> : null}</View>
      </Press>
    </View>
  })
  const menuHeight = Math.min(ROW * 5.5 + HEAD, PAD * 2 + choices.length * ROW + groups * HEAD)
  const menu = !token ? null
    : choices.length === 0
      ? <View layout={{ paddingHorizontal: 14, height: ROW, justifyContent: 'center' }} style={{ background: palette.hover, cornerRadius: 14 }}>
        <T size={13} color={palette.muted}>{(token.trigger === 'file' ? index : index ?? chat?.commands) ? 'No matches' : 'Loading…'}</T>
      </View>
      : <View layout={{ height: menuHeight }} style={{ background: palette.hover, cornerRadius: 14 }}>
        <ScrollView layout={{ flex: 1 }}>
          <ScrollViewContent layout={{ paddingVertical: PAD }}>{rows}</ScrollViewContent>
        </ScrollView>
      </View>
  return <View layout={{ gap: 8 }}>
    {top}
    {docked && menu}
    <TextInput ref={input} multiline placeholder={placeholder}
      layout={{ minHeight: 26, maxHeight: 160, paddingVertical: 2 }}
      onTextChanged={changed} onSelectionChanged={changed} />
    {!docked && menu}
    {bottom}
  </View>
}

export function statusLabel(chat: Chat) {
  if (chat.pending_approvals.length) return 'Needs approval'
  switch (chat.status) {
    case 'starting': case 'opening': case 'loading': return 'Starting…'
    case 'working': return 'Working…'
    case 'ready': return ''
    default: return chat.status[0]!.toUpperCase() + chat.status.slice(1)
  }
}

/**
 * One exchange, laid out like the desktop: the prompt as a heading, a
 * collapsed line of the agent's steps, then its reply as plain text.
 */
export function TurnView({ turn, palette, live }: { turn: Turn; palette: Palette; live: boolean }) {
  const [open, setOpen] = useState(false)
  const tools = turn.tools ?? []
  const steps = tools.length + (turn.plan?.length ? 1 : 0) + (turn.thought ? 1 : 0)
  const last = [...tools].reverse().find(tool => tool.title)?.title
  return <View layout={{ gap: 12 }}>
    <T size={17} weight="semibold">{turn.prompt}</T>
    {steps > 0 && <Press onTap={() => setOpen(!open)} layout={{ minHeight: 28, flexDirection: 'row', alignItems: 'center', justifyContent: 'flex-start', gap: 6 }}>
      <Icon name={open ? 'chevronDown' : 'chevronLeft'} size={11} color={palette.muted} />
      <View layout={{ flexShrink: 1 }}>
        <T size={13} color={palette.muted} lines={1}>{[`${steps} step${steps === 1 ? '' : 's'}`, last].filter(Boolean).join('  ·  ')}</T>
      </View>
      {live && <Pulse color={palette.accent} size={6} />}
    </Press>}
    {open && <Appear layout={{ gap: 8, paddingLeft: 16 }} from={{ x: 0, y: -6 }}>
      {turn.thought ? <T size={13} color={palette.muted}>{turn.thought.trim()}</T> : null}
      {turn.plan?.map((entry, index) => <View key={`plan${index}`} layout={{ flexDirection: 'row', gap: 8, alignItems: 'center' }}>
        <Dot color={entry.status === 'completed' ? palette.ok : entry.status === 'in_progress' ? palette.accent : palette.faint} />
        <View layout={{ flex: 1 }}><T size={13} color={entry.status === 'completed' ? palette.muted : palette.body}>{entry.content}</T></View>
      </View>)}
      {tools.map((tool, index) => <View key={tool.id ?? index} layout={{ flexDirection: 'row', gap: 8, alignItems: 'center' }}>
        <Dot color={tool.status === 'completed' ? palette.ok : tool.status === 'failed' ? palette.danger : palette.accent} />
        <View layout={{ flex: 1 }}><T size={13} color={palette.muted} lines={2}>{tool.title ?? 'Tool'}</T></View>
      </View>)}
    </Appear>}
    {turn.text ? <Markdown text={turn.text.trim()} />
      : live && !steps ? <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
        <Pulse color={palette.accent} size={6} /><T size={14} color={palette.muted}>Thinking…</T>
      </View> : null}
  </View>
}

function ApprovalCard({ ask, onChoose }: { ask: Approval; onChoose: (option: string) => void }) {
  const palette = usePalette()
  return <View layout={{ padding: 14, gap: 12, borderWidth: 1 }} style={{ borderColor: palette.line, cornerRadius: 14 }}>
    <View layout={{ flexDirection: 'row', gap: 8, alignItems: 'center' }}>
      <Dot color={palette.accent} />
      <T size={12} weight="medium" color={palette.accent}>Approval needed</T>
    </View>
    <T size={15}>{ask.title}</T>
    <View layout={{ flexDirection: 'row', flexWrap: 'wrap', gap: 8 }}>
      {ask.options.map((option, index) => <Pill key={option.id} title={option.label} primary={index === 0}
        onTap={() => onChoose(option.id)} />)}
    </View>
  </View>
}
