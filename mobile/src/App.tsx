import { useCallback, useEffect, useRef, useState } from 'react'
import { View, useKeyboardInset, useSafeAreaInsets } from 'nitro-ui-renderer'
import { VibeStore } from 'app-vibestore'
import { useQuery } from './store'
import { previewSession } from './preview'
import { ThemeProvider, usePalette, type HostTheme } from './theme'
import type { Session } from './session'
import { savedPairing, open, PAIRING } from './pairing-session'
import { Connect } from './pairing'
import { Workspace } from './workspace'
export { parsePairing } from './pairing'

export function App() {
  // A paired phone opens straight into the cached workspace.
  const [session, setSession] = useState<Session | undefined>(() => {
    const pairing = savedPairing()
    try { return pairing ? open(pairing) : undefined } catch { return undefined }
  })

  const previousSession = useRef<Session | undefined>(undefined)
  const enterPreview = useCallback(() => {
    previousSession.current = session
    setSession(previewSession())
  }, [session])
  const exitPreview = useCallback(() => {
    setSession(previousSession.current)
    previousSession.current = undefined
  }, [])

  useEffect(() => {
    if (!session || session.preview) return
    void session.store.follow()
    return () => session.store.stop()
  }, [session])

  const disconnect = useCallback(() => {
    session?.store.clear()
    try { VibeStore.removeSecret(PAIRING) } catch { /* nothing saved */ }
    setSession(undefined)
  }, [session])

  return session
    ? <SyncedTheme session={session}><AppFrame session={session} onDisconnect={session.preview ? exitPreview : disconnect} onPreview={enterPreview} onConnected={setSession} /></SyncedTheme>
    : <AppFrame onDisconnect={disconnect} onPreview={enterPreview} onConnected={setSession} />
}

function SyncedTheme({ session, children }: { session: Session; children: React.ReactNode }) {
  const { data } = useQuery(session.store, 'theme', ['theme'], () => session.api.call<HostTheme>('theme.get'))
  return <ThemeProvider theme={data}>{children}</ThemeProvider>
}

function AppFrame({ session, onDisconnect, onPreview, onConnected }: {
  session?: Session; onDisconnect: () => void; onPreview: () => void; onConnected: (session: Session) => void
}) {
  const palette = usePalette()
  const { top, bottom } = useSafeAreaInsets()
  const keyboard = useKeyboardInset()
  const [tint, setTint] = useState<number>()
  return <View layout={{ flex: 1, paddingTop: top, paddingBottom: bottom + keyboard }}
    style={{ background: tint ?? palette.bg }}>
    {session
      ? <Workspace key={session.preview ? 'preview' : 'connected'} session={session} onDisconnect={onDisconnect} onPreview={onPreview} onTint={setTint} />
      : <Connect onConnected={onConnected} onPreview={onPreview} />}
  </View>
}
