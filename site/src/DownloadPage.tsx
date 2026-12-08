import { useMemo } from 'react'
import { Footer, Nav, PlatformIcon, detectOS, formatSize, useRelease, type OS, type Platform } from './site'

const PLATFORMS: { os: OS; name: string; icon: 'mac' | 'windows' | 'linux'; description: string; beta?: boolean; downloads: { id: Platform; label: string }[] }[] = [
  { os: 'mac', name: 'macOS', icon: 'mac', description: 'For Apple silicon and Intel Macs.', downloads: [{ id: 'mac-arm', label: 'Apple silicon' }, { id: 'mac-intel', label: 'Intel' }] },
  { os: 'windows', name: 'Windows', icon: 'windows', description: 'Windows 10 or newer, x64.', beta: true, downloads: [{ id: 'windows', label: 'Installer (.exe)' }] },
  { os: 'linux', name: 'Linux', icon: 'linux', description: 'For Linux, x64.', beta: true, downloads: [{ id: 'appimage', label: 'AppImage' }, { id: 'deb', label: 'Debian / Ubuntu' }] },
]

export default function DownloadPage() {
  const release = useRelease()
  const os = useMemo(detectOS, [])
  const failed = new URLSearchParams(window.location.search).get('error') === 'download'

  return (
    <div className="landing download-page">
      <Nav>
                <a className="btn btn-light btn-sm" href="/">Back home</a>
      </Nav>

      <main>
        <header className="dl-hero">
          <span className="dl-eyebrow">Free · No account</span>
          <h1 className="dl-title">Download</h1>
          <p className="dl-sub">Everything you need to build, together in one quiet window.</p>
          {release && <span className="release-label">Latest release · v{release.version}</span>}
        </header>

        {failed && <p className="download-error" role="alert">Downloads are temporarily unavailable. Please try again shortly.</p>}

        <section className="platforms" aria-label="Choose your platform">
          {PLATFORMS.map((platform) => {
            const yours = platform.os === os
            return (
              <article key={platform.name} className={`platform-card ${yours ? 'is-yours' : ''}`}>
                <div className="platform-card-top">
                  <span className="platform-card-icon"><PlatformIcon name={platform.icon} /></span>
                  {yours && <span className="tag tag-dark">Your system</span>}
                  {platform.beta && <span className="tag">Beta</span>}
                </div>
                <h2>{platform.name}</h2>
                <p>{platform.description}</p>
                <div className="platform-card-actions">
                  {platform.downloads.map(({ id, label }, index) => (
                    <a key={id} className={`btn ${yours && index === 0 ? 'btn-dark' : 'btn-light'} btn-block`} href={`/api/download/${id}`}>
                      <span>{label}</span>
                      <span className="btn-detail">{formatSize(release?.sizes?.[id]) ?? 'Download'}</span>
                    </a>
                  ))}
                </div>
              </article>
            )
          })}
        </section>

        <p className="platform-note">Windows and Linux builds are in beta and may have rough edges. Not sure which Mac you have? Apple menu → About This Mac: “Chip” means Apple silicon.</p>
      </main>

      <Footer />
    </div>
  )
}
