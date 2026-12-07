import { useRef, useState } from 'react'
import { ScrollView, ScrollViewContent, TextInput, View } from 'nitro-ui-renderer'
import { CodeScanner } from 'app-codescanner'
import { VibeStore } from 'app-vibestore'
import type { Project } from './host'
import { usePalette } from './theme'
import { plain, Link, Pill, T } from './ui'
import { type Session, message } from './session'
import { open, PAIRING } from './pairing-session'
/** Reads the link the desktop's Pair a phone dialog shows: vibe://pair?host=…&code=… */
export function parsePairing(text: string): { host: string; code: string } | undefined {
  const query = /^vibe:\/\/pair\?(.+)$/i.exec(plain(text).trim())?.[1]
  if (!query) return undefined
  const fields: Record<string, string> = {}
  for (const part of query.split('&')) {
    const at = part.indexOf('=')
    if (at < 0) continue
    try {
      fields[part.slice(0, at).toLowerCase()] = decodeURIComponent(part.slice(at + 1).replace(/\+/g, ' '))
    } catch {
      return undefined
    }
  }
  return fields.host && fields.code ? { host: fields.host, code: fields.code } : undefined
}

export function Connect({ onConnected, onPreview }: { onConnected: (session: Session) => void; onPreview: () => void }) {
  const palette = usePalette()
  const [error, setError] = useState('')
  const [connecting, setConnecting] = useState(false)
  const [manual, setManual] = useState(false)
  const link = useRef('')
  const address = useRef('')
  const credential = useRef('')

  async function connectTo(host: string, code: string) {
    setConnecting(true)
    setError('')
    try {
      // iOS capitalizes the first letter; addresses and credentials are lowercase.
      const pairing = { origin: plain(host).trim().toLowerCase(), credential: plain(code).trim().toLowerCase() }
      const session = open(pairing)
      const projects = await session.api.call<{ projects: Project[] }>('projects.list')
      session.store.set('projects', projects, ['projects'])
      try { VibeStore.writeSecret(PAIRING, JSON.stringify(pairing)) } catch { /* works until the app closes */ }
      onConnected(session)
    } catch (error) {
      setError(message(error))
    } finally {
      setConnecting(false)
    }
  }

  function connect() {
    if (connecting) return
    if (manual) return void connectTo(address.current, credential.current)
    const pairing = parsePairing(link.current)
    if (!pairing) {
      setError('Paste the whole link from Pair a phone in Vibe on your computer. It starts with vibe://pair')
      return
    }
    void connectTo(pairing.host, pairing.code)
  }

  async function scan() {
    if (connecting) return
    setError('')
    try {
      const text = await CodeScanner.scan()
      if (text === undefined) return
      const pairing = parsePairing(text)
      if (!pairing) {
        setError("That code isn't a x pairing code. Scan the one in Pair a phone on your computer.")
        return
      }
      await connectTo(pairing.host, pairing.code)
    } catch (error) {
      setError(message(error))
    }
  }

  const field = { padding: 14, minHeight: 50 }
  const fieldStyle = { background: palette.hover, cornerRadius: 12 }
  return <ScrollView layout={{ flex: 1 }}>
    <ScrollViewContent layout={{ paddingHorizontal: 28, paddingTop: 120, gap: 14 }}>
      <T size={30} display>VIBE</T>
      <T size={15} color={palette.muted}>Connect to Vibe on your computer.</T>
      <View layout={{ height: 18 }} />
      {!manual && <>
        <Pill primary title="Scan QR code" onTap={() => void scan()} />
        <T size={13} color={palette.muted} align="center">or</T>
      </>}
      {manual
        ? <>
          <TextInput key="address" placeholder="https://vibe.your-tailnet.ts.net" layout={field} style={fieldStyle}
            onTextChanged={event => { address.current = event.text }} />
          <TextInput key="credential" placeholder="Pairing credential" layout={field} style={fieldStyle}
            onTextChanged={event => { credential.current = event.text }} />
        </>
        : <TextInput key="link" placeholder="Paste pairing link" multiline layout={{ ...field, minHeight: 76 }} style={fieldStyle}
          onTextChanged={event => { link.current = event.text }} />}
      {error ? <T size={13} color={palette.danger}>{error}</T> : null}
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, marginTop: 6 }}>
        <Pill primary={manual} title={connecting ? 'Connecting…' : 'Connect'} onTap={connect} />
        <Link title={manual ? 'Use a pairing link' : 'Enter address instead'}
          onTap={() => { setError(''); setManual(!manual) }} />
      </View>
      <Link title="Explore UI with sample data" onTap={onPreview} />
      <View layout={{ height: 24 }} />
      <T size={13} color={palette.muted}>{manual
        ? 'Run  gx host pair phone  on your computer and paste the credential it prints, with the host address.'
        : 'In Vibe on your computer, open the command palette and choose Pair a phone, then scan its code. Copy link in that dialog gives the same link to paste here.'}</T>
    </ScrollViewContent>
  </ScrollView>
}
