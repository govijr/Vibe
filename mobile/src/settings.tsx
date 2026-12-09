// Settings: the paired computer, appearance, and the app itself.
import { useState } from 'react'
import { ScrollView, ScrollViewContent, View } from 'nitro-ui-renderer'
import type { Agent, Hello, Host } from './host'
import type { Store } from './store'
import { useQuery } from './store'
import { usePalette, type HostTheme } from './theme'
import { AgentAvatar, Badge, Card, CardRow, Icon, Press, T } from './ui'
import { useOnline } from './store'
import { hostName } from './home'
import { ColorPicker, type ColorKey } from './colorpicker'

type Session = { api: Host; store: Store; preview?: boolean }
const message = (error: unknown) => error instanceof Error ? error.message : String(error)

/** Every appearance the desktop offers, with its background, text and accent. */
const themes: [id: string, name: string, colors: [number, number, number]][] = [
  ['system', 'System', [0xf4f4f6, 0x1d1d1f, 0x4a6cf7]],
  ['light', 'Light', [0xffffff, 0x1d1d1f, 0x4a6cf7]],
  ['dark', 'Dark', [0x0b0b0c, 0xf2f2f4, 0x7b93ff]],
  ['noir', 'Noir', [0x101012, 0xf0f0f0, 0xef3945]],
  ['midnight', 'Midnight', [0x0e1320, 0xd9e0ee, 0x6aa4ff]],
  ['graphite', 'Graphite', [0x1a1a1a, 0xe4e4e4, 0xf2a33a]],
  ['forest', 'Forest', [0x111d17, 0xd5e4d9, 0x58cf94]],
  ['dusk', 'Dusk', [0x1c1828, 0xe2dcf0, 0xb996ff]],
  ['sonoran', 'Sonoran', [0x1c1715, 0xe7d8c6, 0xeca754]],
  ['ocean', 'Ocean', [0x17232e, 0xdce9ee, 0x57c4d8]],
  ['ember', 'Ember', [0x281b20, 0xf0dfe0, 0xef8793]],
  ['paper', 'Paper', [0xf5efe3, 0x3a3128, 0xc0612b]],
  ['mist', 'Mist', [0xedf1f5, 0x1e2833, 0x2f74d0]],
  ['rose', 'Rose', [0xfaf1f2, 0x3b2a2f, 0xcf3f68]],
  ['linen', 'Linen', [0xf8f4eb, 0x343a46, 0x008da3]],
  ['mint', 'Mint', [0xeff8f4, 0x29443d, 0x008c70]],
  ['buttercream', 'Buttercream', [0xfaf0d8, 0x504033, 0xc6532d]],
  ['lavender', 'Lavender', [0xf4f0fa, 0x403650, 0x8055bd]],
]
const rgba = (rgb: number, alpha = 0xff) => (rgb * 256 + alpha) >>> 0

function useTheme({ api, store }: Session) {
  return useQuery(store, 'theme', ['theme'], () => api.call<HostTheme>('theme.get'))
}

function Group({ title, children, note }: { title?: string; children: React.ReactNode; note?: string }) {
  const palette = usePalette()
  return <View layout={{ gap: 8, paddingTop: 18 }}>
    {title ? <View layout={{ paddingLeft: 6 }}><T size={13} weight="medium" color={palette.muted}>{title}</T></View> : null}
    {children}
    {note ? <View layout={{ paddingHorizontal: 6 }}><T size={12} color={palette.muted}>{note}</T></View> : null}
  </View>
}

export function Settings({ session, onTheme, onDisconnect, onPreview, onProjects, agents = [], agent, onAgent }: {
  session: Session; onTheme: () => void; onDisconnect: () => void; onPreview?: () => void; onProjects: () => void
  agents?: Agent[]; agent?: Agent; onAgent?: (agent: Agent) => void
}) {
  const palette = usePalette()
  const { online } = useOnline(session.store)
  const { data: theme } = useTheme(session)
  const { data: hello } = useQuery(session.store, 'hello', ['hello'], () => session.api.call<Hello>('host.hello'))
  const appearance = themes.find(([id]) => id === theme?.appearance)?.[1] ?? (theme?.appearance === 'custom' ? 'Custom' : 'System')
  const address = session.preview ? 'Sample data, nothing leaves this phone' : session.api.origin.replace(/^https?:\/\//, '')

  return <ScrollView layout={{ flex: 1 }}>
    <ScrollViewContent layout={{ paddingHorizontal: 16, paddingBottom: 40 }}>
      <Group title="Computer">
        <Card>
          <CardRow icon="laptop" iconColor={online ? palette.ok : palette.muted} title={hostName(session)} detail={address}
            trailing={<Badge text={online ? 'Connected' : 'Offline'} tone={online ? 'ok' : 'muted'} />} onTap={() => {}} />
          <CardRow icon="folder" title="Workspaces and folders" onTap={onProjects} />
          <CardRow icon="refresh" title="Reconnect" onTap={() => session.store.invalidate('all')} />
        </Card>
      </Group>
      {agents.length > 0 && <Group title="Agent for new conversations" note="Each agent remembers its own model, reasoning and mode.">
        <Card>
          {agents.map(item => <Press key={item.id} onTap={() => onAgent?.(item)} radius={0} shrink={1}
            layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 13, minHeight: 56 }}>
            <AgentAvatar size={30} />
            <View layout={{ flex: 1, gap: 1 }}>
              <T size={15} lines={1}>{item.name}</T>
              {item.config?.model ? <T size={12} lines={1} color={palette.muted}>
                {item.config.models?.find(model => model.id === item.config?.model)?.name ?? item.config.model}
              </T> : null}
            </View>
            {item.id === agent?.id ? <Icon name="check" size={18} color={palette.accent} /> : null}
          </Press>)}
        </Card>
      </Group>}
      <Group title="Appearance" note="Themes are shared with Vibe on your computer.">
        <Card>
          <CardRow icon="pencil" title="Theme" detail={appearance}
            trailing={<View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
              {theme?.palette && <View layout={{ width: 14, height: 14 }} style={{ background: rgba(theme.palette.accent), cornerRadius: 7 }} />}
              <Icon name="chevronRight" size={15} color={palette.faint} />
            </View>}
            onTap={onTheme} />
        </Card>
      </Group>
      <Group>
        <Card>
          {onPreview ? <CardRow icon="globe" title="Explore with sample data" onTap={onPreview} /> : null}
          <CardRow icon="close" title={session.preview ? 'Leave sample data' : 'Disconnect this phone'} danger trailing={null}
            onTap={onDisconnect} />
        </Card>
      </Group>
      <Group title="About">
        <Card>
          <CardRow icon="shield" title="Vibe Host" trailing={null} onTap={() => {}}
            detail={hello ? [`Protocol ${hello.protocol}`, hello.build].filter(Boolean).join(' · ') : 'Checking…'} />
        </Card>
      </Group>
    </ScrollViewContent>
  </ScrollView>
}

/** Theme cards in a grid, each a small preview of the theme's own colors. */
export function ThemeSettings({ session, onError }: {
  session: Session
  onAsk: (title: string, placeholder: string, action: string, onSubmit: (text: string) => void) => void
  onError: (message: string) => void
}) {
  const palette = usePalette()
  const { data } = useTheme(session)
  const [saving, setSaving] = useState<string>()
  const choose = async (appearance: string, custom?: NonNullable<HostTheme['custom']>) => {
    if (saving) return
    setSaving(appearance)
    try {
      const theme = await session.api.mutate<HostTheme>('theme.set', { appearance, ...(custom ? { custom } : {}) })
      session.store.set('theme', theme, ['theme'])
    } catch (error) { onError(message(error)) } finally { setSaving(undefined) }
  }
  const colors = data?.custom ?? { bg: 0x101418, fg: 0xe8ecef, accent: 0x3ddc97 }
  const hex = (value: number) => `#${value.toString(16).padStart(6, '0')}`
  const [picking, setPicking] = useState<ColorKey>()
  const all: typeof themes = [...themes, ['custom', 'Custom', [colors.bg, colors.fg, colors.accent]]]

  return <View layout={{ flex: 1 }}>
  <ScrollView layout={{ flex: 1 }}>
    <ScrollViewContent layout={{ paddingHorizontal: 16, paddingBottom: 40 }}>
      <View layout={{ flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'space-between', rowGap: 14, paddingTop: 12 }}>
        {all.map(([id, name, [bg, fg, accent]]) => {
          const selected = (data?.appearance ?? 'system') === id
          return <View key={id} layout={{ width: '48%', gap: 6 }}>
            <View layout={{ borderWidth: 2, padding: 2 }}
              style={{ borderColor: selected ? palette.accent : 0x00000000, cornerRadius: 22 }}>
            <Press onTap={() => id === 'custom' ? setPicking('accent') : void choose(id)} radius={18} background={rgba(bg)}
              layout={{ height: 88, padding: 12, justifyContent: 'space-between' }}>
              <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
                <T size={22} weight="semibold" color={rgba(fg)}>Aa</T>
                <View layout={{ paddingHorizontal: 6, paddingVertical: 2 }} style={{ background: rgba(fg, 0x1f), cornerRadius: 6 }}>
                  <T size={12} color={rgba(fg)}>~/</T>
                </View>
                <View layout={{ width: 7, height: 16 }} style={{ background: rgba(accent), cornerRadius: 2 }} />
              </View>
              <View layout={{ flexDirection: 'row', gap: 4 }}>
                {[accent, fg, 0xef5f5f, 0xf2c14e, 0x5fd38d, 0x6aa4ff].map((dot, index) =>
                  <View key={index} layout={{ width: 12, height: 12 }} style={{ background: rgba(dot, index === 1 ? 0x80 : 0xff), cornerRadius: 6 }} />)}
              </View>
            </Press>
            </View>
            <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 5, paddingLeft: 4 }}>
              {selected && <Icon name="check" size={13} color={palette.accent} />}
              <T size={13} weight={selected ? 'semibold' : 'regular'} color={selected ? palette.ink : palette.muted}>
                {saving === id ? 'Applying…' : name}
              </T>
            </View>
          </View>
        })}
      </View>
      <Group title="Custom colors">
        <Card>
          {([['bg', 'Background'], ['fg', 'Text'], ['accent', 'Accent']] as const).map(([key, label]) =>
            <CardRow key={key} title={label} detail={hex(colors[key])}
              trailing={<View layout={{ width: 22, height: 22, borderWidth: 1 }}
                style={{ background: rgba(colors[key]), cornerRadius: 11, borderColor: palette.line }} />}
              onTap={() => setPicking(key)} />)}
        </Card>
      </Group>
    </ScrollViewContent>
  </ScrollView>
    {picking && <ColorPicker initial={colors} start={picking} onClose={() => setPicking(undefined)}
      onApply={next => void choose('custom', next)} />}
  </View>
}
