import { useEffect, useState, type ReactNode } from 'react'

// Pieces shared by the landing page and /download: nav, footer, release metadata,
// platform detection and the small icon set.

export const GITHUB = 'https://github.com/govijr/gx-extensions'

export type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'
export type Release = { version: string; sizes?: Partial<Record<Platform, number>> }

/** Latest release version and file sizes; null until loaded (or if the API is down). */
export function useRelease(): Release | null {
  const [release, setRelease] = useState<Release | null>(null)
  useEffect(() => {
    const controller = new AbortController()
    fetch('/api/download', { signal: controller.signal })
      .then((response) => (response.ok ? response.json() : Promise.reject()))
      .then((data: Release) => setRelease(data))
      .catch(() => { /* Download links still work without the metadata. */ })
    return () => controller.abort()
  }, [])
  return release
}

export const formatSize = (bytes?: number) => (bytes ? `${(bytes / 1e6).toFixed(1)} MB` : null)

export type OS = 'mac' | 'windows' | 'linux' | 'other'

export function detectOS(): OS {
  if (typeof navigator === 'undefined') return 'other'
  const ua = navigator.userAgent
  if (/iPhone|iPad|iPod|Android/i.test(ua)) return 'other'
  if (/Mac/i.test(ua)) return 'mac'
  if (/Win/i.test(ua)) return 'windows'
  if (/Linux|X11/i.test(ua)) return 'linux'
  return 'other'
}

/** The one-click download for this visitor: Macs get Apple silicon, Linux and phones go to the chooser. */
export function primaryDownload(os: OS): { href: string; label: string; platform?: Platform; icon: 'mac' | 'windows' | 'linux' | null } {
  if (os === 'mac') return { href: '/api/download/mac-arm', label: 'Download for macOS', platform: 'mac-arm', icon: 'mac' }
  if (os === 'windows') return { href: '/api/download/windows', label: 'Download for Windows', platform: 'windows', icon: 'windows' }
  if (os === 'linux') return { href: '/download', label: 'Download for Linux', icon: 'linux' }
  return { href: '/download', label: 'Download vibe', icon: null }
}

/** Fades sections up as they scroll in. Elements opt in with the .reveal class. */
export function useReveal() {
  useEffect(() => {
    const nodes = document.querySelectorAll<HTMLElement>('.reveal')
    if (!('IntersectionObserver' in window) || window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      nodes.forEach((node) => node.classList.add('is-visible'))
      return
    }
    const observer = new IntersectionObserver(
      (entries) => entries.forEach((entry) => {
        if (!entry.isIntersecting) return
        entry.target.classList.add('is-visible')
        observer.unobserve(entry.target)
      }),
      { rootMargin: '0px 0px -8% 0px', threshold: 0.08 },
    )
    nodes.forEach((node) => observer.observe(node))
    return () => observer.disconnect()
  }, [])
}

export function PlatformIcon({ name, className = 'platform-icon' }: { name: 'mac' | 'windows' | 'linux'; className?: string }) {
  // Masked so the logo takes the text colour, whatever palette the page is in.
  if (name === 'linux') return <span className={`inline-block bg-current [mask:url('/linux.svg')_center/contain_no-repeat] ${className}`} aria-hidden="true" />
  return (
    <svg className={className} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      {name === 'windows' ? <path d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z" /> : (
        <path d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.338 2.25-1.273 3.714 1.338.104 2.715-.688 3.559-1.701" />
      )}
    </svg>
  )
}

export function DownloadIcon() {
  return <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M12 3v12m-4-4 4 4 4-4M5 19h14" /></svg>
}

export function ArrowIcon() {
  return <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M5 12h14m-6-6 6 6-6 6" /></svg>
}

export function Nav({ children }: { children?: ReactNode }) {
  const [scrolled, setScrolled] = useState(false)
  useEffect(() => {
    const onScroll = () => setScrolled(window.scrollY > 8)
    onScroll()
    window.addEventListener('scroll', onScroll, { passive: true })
    return () => window.removeEventListener('scroll', onScroll)
  }, [])
  return (
    <nav className={`site-nav ${scrolled ? 'is-scrolled' : ''}`} aria-label="Main navigation">
      <div className="site-nav-inner">
        <a className="site-nav-brand" href="/" aria-label="vibe home">VIBE</a>
        <div className="site-nav-links">{children}</div>
      </div>
    </nav>
  )
}

export function Footer() {
  return (
    <footer className="site-footer">
      <div className="site-footer-inner">
        <span>vibe · © govi 2026</span>
        <div className="site-footer-links">
          
          <a href="/download">Download</a>
          <a href={GITHUB}>Extensions</a>
        </div>
      </div>
    </footer>
  )
}
