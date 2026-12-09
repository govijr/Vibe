import { useCallback, useEffect, useRef, useState } from 'react'
import { Keyboard, TextInput, View } from 'nitro-ui-renderer'
import type { TextInputRef } from 'nitro-ui-renderer'
import { VibeStore } from 'app-vibestore'
import { HostError } from './host'
import type { Agent, ConfigKind, Hello, HistoryItem, Project } from './host'
import { useOnline } from './store'
import { alpha, usePalette } from './theme'
import { Appear, EdgeSwipe, GlassButton, GlassPill, Header, Icon, plain, Menu, Pill, PillIcon, Press, T, useSheet, type MenuSection } from './ui'
import { Terminal } from './terminal'
import { Home } from './home'
import { Settings, ThemeSettings } from './settings'
import { type Session, type Picks } from './session'
import { useProjects, useAgents, useLive } from './queries'
import { Conversation } from './conversation'
import { Empty, History, Transcript, Projects, GitChanges, Files, Previews } from './screens'
type Screen = 'home' | 'chat' | 'history' | 'projects' | 'files' | 'terminal' | 'previews' | 'transcript' | 'changes' | 'theme' | 'settings'
const titles: Record<Screen, string> = {
  home: '', chat: '', history: 'Conversations', projects: 'Projects', files: 'Files', terminal: 'Terminal',
  previews: 'Previews', transcript: 'Conversation', changes: 'Changes', theme: 'Appearance', settings: 'Settings',
}

/** The app's own memory between launches: last project, chosen agent. */
function savedPreference(key: string) {
  try { return VibeStore.read(key) } catch { return undefined }
}
function savePreference(key: string, value: string | undefined) {
  try { value === undefined ? VibeStore.remove(key) : VibeStore.write(key, value) } catch { /* memory only */ }
}

type Overlay =
  | { kind: 'menu'; sections: MenuSection[] }
  | { kind: 'ask'; title: string; placeholder: string; action: string; multiline?: boolean; onSubmit: (text: string) => void }


export function Workspace({ session, onDisconnect, onPreview, onTint }: {
  session: Session; onDisconnect: () => void; onPreview: () => void; onTint: (color: number | undefined) => void
}) {
  const previewPreferences = useRef<Record<string, string>>({})
  const remembered = (key: string) => session.preview ? previewPreferences.current[key] : savedPreference(key)
  const remember = (key: string, value: string | undefined) => {
    if (!session.preview) return savePreference(key, value)
    if (value === undefined) delete previewPreferences.current[key]
    else previewPreferences.current[key] = value
  }
  const palette = usePalette()
  const { data: projectList } = useProjects(session)
  const { data: agentList } = useAgents(session)
  const { data: live } = useLive(session)
  const { online, error: networkError } = useOnline(session.store)
  const projects = projectList?.projects ?? []
  // A host from before protocol 2 doesn't know host.hello.
  const [outdated, setOutdated] = useState(false)
  useEffect(() => {
    session.api.call<Hello>('host.hello')
      .then(hello => setOutdated(hello.protocol < 2 || !['complete.index', 'git.branches', 'chat.warm', 'pty.open'].every(method => hello.methods.includes(method))))
      .catch(error => { if (!(error instanceof HostError && error.offline)) setOutdated(true) })
  }, [session])
  const agents = agentList ?? []

  const [projectId, setProjectId] = useState(() => remembered('project'))
  const project = projects.find(item => item.id === projectId) ?? projects[0]
  // Screens stack like a navigation controller; going to one already on the
  // stack goes back to it.
  const [stack, setStack] = useState<Screen[]>(['home'])
  const screen = stack[stack.length - 1]!
  const [shellId, setShellId] = useState<string>()
  const [chatId, setChatId] = useState<string>()
  const [transcript, setTranscript] = useState<HistoryItem>()
  const [agentId, setAgentId] = useState(() => remembered('agent'))
  const agent = agents.find(item => item.id === agentId) ?? agents[0]
  const [error, setError] = useState('')
  const [fileTarget, setFileTarget] = useState<string>()
  const report = useCallback((text: string) => setError(text), [])
  // A new conversation's first message waits here until its agent is ready,
  // so leaving the screen doesn't lose it.
  const queued = useRef(new Map<string, { text: string; skills: string[]; chats: string[] }>())

  const waiting = (live ?? []).some(chat => chat.pending_approvals.length > 0)

  // Menus and name prompts draw over everything, as the desktop's popovers do.
  const [overlay, setOverlay] = useState<Overlay>()
  const showMenu = useCallback((sections: MenuSection[]) => {
    Keyboard.dismiss({ animated: true }).catch(() => {})
    setOverlay({ kind: 'menu', sections })
  }, [])
  const ask = useCallback((title: string, placeholder: string, action: string, onSubmit: (text: string) => void, multiline?: boolean) =>
    setOverlay({ kind: 'ask', title, placeholder, action, onSubmit, multiline }), [])

  // The model, effort and mode a new conversation starts on, per agent.
  const [picks, setPicks] = useState<Picks>(() => {
    try { return JSON.parse(remembered('picks') ?? '{}') as Picks } catch { return {} }
  })
  const pick = useCallback((agent: string, kind: ConfigKind, value: string) => setPicks(old => {
    const next = { ...old, [agent]: { ...old[agent], [kind]: value } }
    remember('picks', JSON.stringify(next))
    return next
  }), [])

  const go = (next: Screen) => {
    setError('')
    setStack(old => {
      const at = old.indexOf(next)
      return at >= 0 ? old.slice(0, at + 1) : [...old, next]
    })
  }
  const back = () => { setError(''); setStack(old => old.length > 1 ? old.slice(0, -1) : old) }
  const home = () => { setError(''); setStack(['home']) }
  useEffect(() => { onTint(screen === 'terminal' ? 0x0a0a0aff : undefined) }, [screen, onTint])
  const selectProject = (id: string) => { setProjectId(id); remember('project', id) }
  const openTerminal = (next: Project, shell?: string) => {
    if (!projectList?.terminal) return report('Commands are off on this host.')
    selectProject(next.id)
    setShellId(shell)
    go('terminal')
  }
  const newChatIn = (next: Project) => { selectProject(next.id); setChatId(undefined); go('chat') }
  const openProject = async (id: string) => {
    await session.store.load('projects').catch(() => undefined)
    setProjectId(id)
    remember('project', id)
    setChatId(undefined)
    go('chat')
  }
  const newChat = () => { setChatId(undefined); go('chat') }
  const pickProject = (next: Project) => {
    setProjectId(next.id)
    remember('project', next.id)
    setChatId(undefined)
    go('chat')
  }
  const openChat = (chat: { id: string; project?: string }) => {
    if (chat.project && chat.project !== project?.id) {
      setProjectId(chat.project)
      remember('project', chat.project)
    }
    setChatId(chat.id)
    go('chat')
  }
  const pickAgent = (next: Agent) => { setAgentId(next.id); remember('agent', next.id) }
  const runAction = (name: string) => {
    switch (name) {
      case 'new': return newChat()
      case 'history': return go('history')
      case 'files': setFileTarget(undefined); return go('files')
      case 'changes': return go('changes')
      case 'terminal': return project ? openTerminal(project) : undefined
      case 'browser': return go('previews')
      case 'projects': return go('projects')
      default: return report(`/${name} is only on the desktop for now.`)
    }
  }

  // Errors float in as a toast and leave on their own.
  useEffect(() => {
    if (!error) return
    const timer = setTimeout(() => setError(''), 6000)
    return () => clearTimeout(timer)
  }, [error])
  const toast = error ? <View key={error} layout={{ position: 'absolute', top: 6, left: 14, right: 14 }}>
    <Appear from={{ x: 0, y: -14 }} duration={0.38}>
      <Press onTap={() => setError('')} radius={18} shrink={0.98} background={palette.dark ? palette.card : palette.bg}
        layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 14, paddingVertical: 12 }}>
        <Icon name="xCircle" size={18} color={palette.danger} />
        <View layout={{ flex: 1 }}><T size={14} color={palette.ink}>{error}</T></View>
        <Icon name="close" size={14} color={palette.muted} />
      </Press>
    </Appear>
  </View> : null
  const notices = <>
    {outdated && <View layout={{ marginHorizontal: 16, marginBottom: 6, padding: 10, flexDirection: 'row', gap: 8, alignItems: 'center' }}
      style={{ background: alpha(palette.warn, 0x1c), cornerRadius: 12 }}>
      <Icon name="refresh" size={14} color={palette.warn} />
      <View layout={{ flex: 1 }}><T size={12} color={palette.warn}>Vibe on your computer is older than this app. Update and reopen it for branches, models and the terminal.</T></View>
    </View>}
    {!online && <View layout={{ marginHorizontal: 16, marginBottom: 6, paddingHorizontal: 12, paddingVertical: 8, flexDirection: 'row', gap: 8, alignItems: 'center' }}
      style={{ background: palette.card, cornerRadius: 12 }}>
      <View layout={{ width: 7, height: 7 }} style={{ background: palette.faint, cornerRadius: 3.5 }} />
      <View layout={{ flex: 1 }}><T size={12} color={palette.muted} lines={2}>{`Offline · showing saved data${networkError ? `. ${networkError}` : ''}`}</T></View>
    </View>}
  </>
  const overlayView = overlay && <OverlayView overlay={overlay} onClose={() => setOverlay(undefined)} />

  if (screen === 'home' || (projectList && !project && screen !== 'theme' && screen !== 'settings')) return <View layout={{ flex: 1 }}>
    {notices}
    <Appear key="home" layout={{ flex: 1 }} from={{ x: -16, y: 0 }}>
      <Home session={session} projects={projects} live={live ?? []} terminal={!!projectList?.terminal} online={online}
        current={project}
        onOpenChat={openChat} onNewChat={newChatIn} onTerminal={openTerminal}
        onTranscript={(item, id) => { selectProject(id); setTranscript(item); go('transcript') }}
        onHistory={next => { selectProject(next.id); go('history') }}
        onSettings={() => go('settings')} onMenu={showMenu} />
    </Appear>
    {toast}
    {overlayView}
  </View>

  if (screen === 'terminal' && project) return <View layout={{ flex: 1 }}>
    <EdgeSwipe key="terminal" onBack={back}>
      <Appear layout={{ flex: 1 }} from={{ x: 0, y: 24 }}>
        <Terminal key={`${project.id}:${shellId ?? ''}`} session={session} project={project} initialShell={shellId}
          onBack={back} onError={report} onMenu={showMenu} onAsk={ask} />
      </Appear>
    </EdgeSwipe>
    {toast}
    {overlayView}
  </View>

  const subtitle = project ? [project.label ?? project.name, project.branch].filter(Boolean).join(' · ') : undefined
  const pushed = screen !== 'chat'
  return <View layout={{ flex: 1 }}>
    <EdgeSwipe key={screen === 'chat' ? `chat:${project?.id}:${chatId ?? 'new'}` : screen} onBack={screen === 'chat' ? home : back}>
      {pushed && <Header title={screen === 'transcript' ? 'Saved conversation' : titles[screen]}
        subtitle={['files', 'changes', 'previews'].includes(screen) ? subtitle : undefined} onBack={back}
        trailing={screen === 'files' || screen === 'changes'
          ? <GlassPill>
            <PillIcon name="folder" active={screen === 'files'} onTap={() => { setFileTarget(undefined); go('files') }} />
            <PillIcon name="diff" active={screen === 'changes'} onTap={() => go('changes')} />
          </GlassPill>
          : screen === 'history' ? <GlassButton name="compose" size={42} onTap={newChat} /> : undefined} />}
      {notices}
      {/* Each screen eases in: pushed screens from the right, the chat in place. */}
      <Appear key={screen === 'chat' ? `chat:${project?.id}:${chatId ?? 'new'}` : `${screen}:${fileTarget ?? ''}`} layout={{ flex: 1 }}
        from={screen === 'chat' ? { x: 0, y: 8 } : { x: 28, y: 0 }}>
      {screen === 'theme' ? <ThemeSettings session={session} onAsk={ask} onError={report} />
        : screen === 'settings' ? <Settings session={session} onTheme={() => go('theme')} onDisconnect={onDisconnect}
          onPreview={session.preview ? undefined : onPreview} onProjects={() => go('projects')} agents={agents} agent={agent} onAgent={pickAgent} />
        : !project ? <Empty text="Loading…" />
        : screen === 'projects' ? <Projects projects={projects} current={project} onPick={pickProject} onDisconnect={onDisconnect} onPreview={session.preview ? undefined : onPreview} onTheme={() => go('theme')} />
          : screen === 'history' ? <History session={session} projects={projects} project={project} chatId={chatId} live={live ?? []}
            onNew={newChat} onProjects={() => go('projects')} onOpen={openChat} onTranscript={(item, id) => { setProjectId(id); remember('project', id); setTranscript(item); go('transcript') }} />
            : screen === 'transcript' && transcript ? <Transcript session={session} project={project} item={transcript}
              agent={agent} onOpen={id => openChat({ id })} onError={report} />
              : screen === 'changes' ? <GitChanges session={session} project={project} onOpenFile={path => { setFileTarget(path); go('files') }} />
                : screen === 'files' ? <Files key={fileTarget ?? ''} session={session} project={project} onError={report} initialFile={fileTarget} />
                : screen === 'previews' ? <Previews session={session} project={project} onError={report} />
                    : <Conversation key={`${project.id}:${chatId ?? 'new'}`} session={session} project={project}
                      chatId={chatId} onChat={setChatId} agents={agents} agent={agent} onAgent={pickAgent}
                      picks={picks} onPick={pick} projects={projects} onOpenProject={id => void openProject(id)}
                      onMenu={showMenu} onAsk={ask} onHome={home} onNew={newChat} waiting={waiting}
                      queued={queued.current} onAction={runAction} onError={report} />}
      </Appear>
    </EdgeSwipe>
    {toast}
    {overlayView}
  </View>
}

function OverlayView({ overlay, onClose }: { overlay: Overlay; onClose: () => void }) {
  if (overlay.kind === 'menu') return <Menu sections={overlay.sections} onClose={onClose} />
  return <Ask key={overlay.title} {...overlay} onClose={onClose} />
}

/** A one-field prompt over the screen, for branch names and commands. */
function Ask({ title, placeholder, action, multiline, onSubmit, onClose }: {
  title: string; placeholder: string; action: string; multiline?: boolean
  onSubmit: (text: string) => void; onClose: () => void
}) {
  const palette = usePalette()
  const input = useRef<TextInputRef>(null)
  const text = useRef('')
  const { shade, sheet, dismiss } = useSheet(onClose)
  useEffect(() => { input.current?.focus() }, [])
  const submit = () => {
    const value = plain(text.current).trim()
    if (!value) return
    dismiss(() => onSubmit(value))
  }
  return <View layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, justifyContent: 'flex-end' }}>
    <View ref={shade.bind} layout={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0 }} style={{ background: 0x00000059 }}>
      <Press onTap={() => dismiss()} radius={0} shrink={1} layout={{ flex: 1 }}><View /></Press>
    </View>
    <View ref={sheet.bind} layout={{ margin: 8, padding: 18, gap: 14 }}
      style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 30, cornerCurve: 'continuous',
        boxShadow: [{ offsetX: 0, offsetY: 10, blurRadius: 40, color: 0x00000033 }] }}>
      <T size={17} weight="semibold">{title}</T>
      <TextInput ref={input} placeholder={placeholder} multiline={multiline}
        layout={{ minHeight: multiline ? 96 : 46, maxHeight: 180, paddingHorizontal: 14, paddingVertical: 11 }}
        style={{ background: palette.hover, cornerRadius: 14 }}
        onTextChanged={change => { text.current = change.text }} />
      <View layout={{ flexDirection: 'row', gap: 10 }}>
        <Pill large grow title="Cancel" onTap={() => dismiss()} />
        <Pill large grow primary title={action} onTap={submit} />
      </View>
    </View>
  </View>
}
