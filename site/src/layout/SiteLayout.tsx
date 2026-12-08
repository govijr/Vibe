import { useEffect, useState, type ReactNode } from 'react'
import { randomPalette } from './palette'

export default function SiteLayout({ children }: { children: ReactNode }) {
  const [palette, setPalette] = useState<[string, string, string]>(['#ffffff', '#111111', '#7541d9'])

  useEffect(() => {
    const root = document.documentElement
    const [background, foreground, accent] = palette
    root.style.setProperty('--paper', background)
    root.style.setProperty('--ink', foreground)
    root.style.setProperty('--muted', `color-mix(in srgb, ${foreground} 72%, ${background})`)
    root.style.setProperty('--faint', `color-mix(in srgb, ${foreground} 55%, ${background})`)
    root.style.setProperty('--rule', `color-mix(in srgb, ${foreground} 25%, ${background})`)
    root.style.setProperty('--well', `color-mix(in srgb, ${foreground} 7%, ${background})`)
    root.style.setProperty('--accent', accent)
    return () => { for (const key of ['--paper', '--ink', '--muted', '--faint', '--rule', '--well', '--accent']) root.style.removeProperty(key) }
  }, [palette])

  const shuffleColors = () => setPalette(randomPalette())

  return (
    <div className="field-landing mx-auto grid max-w-[1800px] gap-8 px-6 py-7 min-[761px]:grid-cols-[minmax(0,1fr)_120px] min-[761px]:gap-8 min-[761px]:p-[clamp(36px,5vw,80px)]">
      <aside className="flex flex-wrap items-center justify-between gap-x-6 gap-y-4 text-sm min-[761px]:col-start-2 min-[761px]:row-start-1 min-[761px]:flex-col min-[761px]:items-start min-[761px]:justify-start min-[761px]:gap-6">
        <nav className="flex flex-wrap items-center gap-x-4 gap-y-2 min-[761px]:flex-col min-[761px]:items-start min-[761px]:gap-1 [&_a]:text-ink [&_a]:no-underline [&_a:hover]:text-accent [&_a:hover]:underline [&_a:focus-visible]:outline-2 [&_a:focus-visible]:outline-offset-5 [&_span]:text-faint" aria-label="Main navigation">
          <a href="/#app">App</a>
          <a href="https://github.com/govijr/gx-cli">CLI</a>
          <a href="https://github.com/govijr/govi-fonts">Fonts</a>
          <span aria-disabled="true">TUI</span>
          <a href="https://github.com/govijr/agent-phone-v2">Github</a>
          <span aria-disabled="true">X</span>
        </nav>
        <button className="whitespace-nowrap border-0 border-b border-solid border-current bg-transparent pb-0.5 text-ink hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-5" type="button" onClick={shuffleColors}>
          Shuffle
        </button>
      </aside>
      <main className="min-w-0 w-full mx-auto max-w-[1400px] text-left min-[761px]:col-start-1 min-[761px]:row-start-1" id="app">
        {children}
      </main>
    </div>
  )
}
