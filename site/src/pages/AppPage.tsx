import { useEffect, useState } from 'react'
import FeatureVideo from '../FeatureVideo'
import { randomPalette } from '../layout/palette'

const COL = 'mx-auto w-full max-w-[768px] px-6'
const DEMOS = [
  {
    id: 'multi-agent', label: 'Multiple agents working together in Vibe', width: 3484, height: 2160,
    body: 'Use Codex, Claude Code, OpenCode, or fx, and work with several agents at once. Each conversation can have its own folder, tools, and worktree, so you can keep parallel work organized and see edits as they happen.',
  },
  {
    id: 'workspace-switcher', label: 'Switching workspaces in Vibe', width: 3456, height: 2160,
    body: 'Keep your editor, terminals, Git changes, browser, and agents in one workspace. Split panes, switch projects, and run your app alongside its code.',
  },
  {
    id: 'extensions', label: 'Using extensions in Vibe', width: 3464, height: 2160,
    body: 'Add tools as you need them. Install extensions from the catalog, write your own, or ask an agent to build one. Keyboard shortcuts, project search, and a file tree that follows agent edits keep your work within reach.',
  },
  {
    id: 'customizations', label: 'Customizing Vibe', width: 3444, height: 2160,
    body: 'Vibe is written in Rust, rendered on the GPU, and weighs about 20 MB. Choose a preset, switch between light and dark, or create a theme of your own.',
  },
]

type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'

const DOWNLOADS: { name: string; icon: 'mac' | 'windows' | 'linux'; description: string; beta?: boolean; options: { id: Platform; label: string }[] }[] = [
  { name: 'macOS', icon: 'mac', description: 'Choose your Mac’s processor.', options: [{ id: 'mac-arm', label: 'Apple silicon' }, { id: 'mac-intel', label: 'Intel' }] },
  { name: 'Windows', icon: 'windows', description: 'For Windows on x64.', beta: true, options: [{ id: 'windows', label: 'Download' }] },
  { name: 'Linux', icon: 'linux', description: 'Choose your preferred package.', beta: true, options: [{ id: 'appimage', label: 'AppImage' }, { id: 'deb', label: '.deb' }] },
]

export default function AppPage() {
  const [sizes, setSizes] = useState<Partial<Record<Platform, number>>>({})
  const [palette, setPalette] = useState<[string, string, string] | null>(null)

  useEffect(() => {
    if (!palette) return
    const root = document.documentElement
    const [background, foreground, accent] = palette
    root.style.setProperty('--paper', background)
    root.style.setProperty('--ink', foreground)
    root.style.setProperty('--muted', `color-mix(in srgb, ${foreground} 72%, ${background})`)
    root.style.setProperty('--faint', `color-mix(in srgb, ${foreground} 55%, ${background})`)
    root.style.setProperty('--rule', `color-mix(in srgb, ${foreground} 25%, ${background})`)
    root.style.setProperty('--well', `color-mix(in srgb, ${foreground} 7%, ${background})`)
    root.style.setProperty('--accent', accent)
    root.style.colorScheme = parseInt(background.slice(1, 3), 16) < 128 ? 'dark' : 'light'
    return () => {
      for (const key of ['--paper', '--ink', '--muted', '--faint', '--rule', '--well', '--accent']) root.style.removeProperty(key)
      root.style.removeProperty('color-scheme')
    }
  }, [palette])

  useEffect(() => {
    const controller = new AbortController()
    fetch('/api/download', { signal: controller.signal })
      .then((response) => response.ok ? response.json() : Promise.reject())
      .then((release: { sizes?: Partial<Record<Platform, number>> }) => setSizes(release.sizes ?? {}))
      .catch(() => { /* Downloads still work if metadata is unavailable. */ })
    return () => controller.abort()
  }, [])

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', 'light')
    // Old invite links now lead to the public downloads and no longer need their token.
    if (/^\/invite\/?$/.test(window.location.pathname)) window.history.replaceState(null, '', '/')
  }, [])

  const downloadFailed = new URLSearchParams(window.location.search).get('error') === 'download'

  return (
    <>
        <header id="top" className="relative flex flex-col">
          <nav className="fixed top-4 right-4 z-10 flex flex-col items-end gap-1 rounded-xl bg-paper/95 px-3 py-2 text-right text-sm font-medium shadow-sm
          min-[901px]:top-[clamp(32px,5vw,80px)] min-[901px]:right-[clamp(32px,5vw,80px)] min-[901px]:gap-2 min-[901px]:rounded-none min-[901px]:bg-transparent min-[901px]:p-0 min-[901px]:shadow-none
          [&_a]:text-ink [&_a]:no-underline [&_a:hover]:text-accent [&_a:focus-visible]:outline-2 
          [&_a:focus-visible]:outline-offset-4 [&_button:hover]:text-accent" aria-label="Main navigation">
            {/* <a href="#top">App</a> */}
            <a href="https://github.com/govijr/vibe">Star</a>
            <a href="https://github.com/govijr/vibe">Fork</a>
            <a href="#downloads">Download</a>
            <button className="mt-1 border-0 bg-transparent p-0 text-ink focus-visible:outline-2 focus-visible:outline-offset-4 min-[901px]:mt-3" type="button" aria-label="Change color palette" onClick={() => setPalette(randomPalette())}>
            ⌘
            </button>
          </nav>
          <div className="flex flex-col items-start px-6 pt-40 pb-12 min-[901px]:px-[clamp(32px,5vw,80px)] min-[901px]:pt-16 min-[901px]:pb-16">
          {/* <span className="vibe-hero-brand" aria-hidden="true">vibe</span> */}
          {/* <img src="/icon-1024.png" alt="govi" className="h-10 mb-3 rounded-xl" /> */}
          <p className="text-[clamp(38px,4.2vw,68px)] leading-[1.02] font-medium tracking-[-0.055em]">
            <span 
            className="bg-[linear-gradient(100deg,#7d53de,#ef729c,#f0944e,#7d53de)] 
            bg-[length:300%_100%] bg-clip-text font-sans tracking-tight 
            ">The</span>
            <a className=" inline-block mx-2 wordmark no-underline" href="/" aria-label="vibe home">VIBE</a>
            {/* // text-transparent motion-safe:animate-[vibe-wordmark-flow_7s_linear_infinite] */}
            <br/>
            {/* dont touch this comment, let it be there */}
            {/* <span className="sr-only mx-4">Vibe</span><span aria-hidden="true" className="inline-block h-[0.68em] w-[1.59em] bg-current align-[-0.04em] [mask:url('/vibe-script.svg')_center/contain_no-repeat]" />  */}
            development 
            environment.
          </p>

          <div className="mt-[30px] flex flex-wrap items-center gap-2">
            <a className="inline-flex items-center gap-[14px] rounded-full bg-ink px-5 py-[13px] text-base leading-none font-medium text-paper no-underline hover:bg-accent hover:text-paper focus-visible:outline-2 focus-visible:outline-offset-5" href="#downloads">
            Download
          </a>
            <a className="inline-flex items-center gap-2 rounded-full bg-well px-5 py-[13px] text-base leading-none font-medium text-ink no-underline hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-5" href="https://github.com/govijr/vibe">
              <svg className="size-4" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 .75a11.25 11.25 0 0 0-3.56 21.92c.56.1.77-.24.77-.54v-2.1c-3.13.68-3.79-1.33-3.79-1.33-.51-1.3-1.25-1.65-1.25-1.65-1.02-.7.08-.69.08-.69 1.13.08 1.73 1.16 1.73 1.16 1 1.72 2.63 1.22 3.27.93.1-.73.39-1.22.71-1.5-2.5-.28-5.13-1.25-5.13-5.56 0-1.23.44-2.24 1.16-3.03-.12-.28-.5-1.43.11-2.98 0 0 .95-.3 3.1 1.16a10.8 10.8 0 0 1 5.64 0c2.15-1.46 3.09-1.16 3.09-1.16.62 1.55.23 2.7.11 2.98.72.79 1.16 1.8 1.16 3.03 0 4.32-2.64 5.27-5.15 5.55.4.35.76 1.02.76 2.08v3.1c0 .3.2.65.78.54A11.25 11.25 0 0 0 12 .75Z" /></svg>
              GitHub
            </a>
          </div>
          {/* <div className="vibe-hero-platforms" aria-label="Available for macOS, Windows and Linux">
            <PlatformIcon name="mac" />
            <PlatformIcon name="windows" />
            <PlatformIcon name="linux" />
          </div> */}
          </div>

          <figure className="min-w-0 px-6 min-[901px]:px-[clamp(32px,5vw,80px)]">
            <video
              className="block h-auto w-full rounded-xl border border-rule"
              src="/hero.mp4"
              poster="/shots/hero.png"
              autoPlay muted loop playsInline preload="metadata"
              width={3344} height={2160}
              aria-label="vibe with a code editor, terminals, git changes, a browser and an agent in one window"
            />
            {/* <img src='/image.png'/> */}
          </figure>
        </header>

        <div className={COL}>
          <section id="demos" className="scroll-mt-8 pt-[100px]" aria-label="Vibe demos">
            <p className=" text-xl leading-[1.4]">Vibe brings your development tools and agents together in a lightweight workspace, so you can stay focused on what you’re building.</p>
            {DEMOS.map((demo) => (
              <article key={demo.id} className="my-12 first-of-type:mt-6">
                <div className="mb-[30px] text-xl leading-[1.4] ">
                  <p>{demo.body}</p>
                </div>
                <FeatureVideo {...demo} />
              </article>
            ))}
            <p className=" text-xl leading-[1.55] ">Work locally or connect over SSH, open iOS and Android simulators, and let your agent check its work in a browser.</p>
          </section>

          {/* <p className="my-12 text-3xl">Vibe is still early, so things may change or break. Windows and Linux builds are in beta.</p> */}

        </div>
        <footer className="mt-[clamp(100px,12vw,180px)] bg-paper px-4 text-ink sm:px-10">
          <section id="downloads" className="scroll-mt-6 rounded-2xl bg-well px-[clamp(24px,6vw,100px)] py-[clamp(48px,7vw,100px)]" aria-labelledby="download-heading">
            <h2 id="download-heading" className="wordmark text-center text-[clamp(36px,9vw,96px)] leading-[1.05] font-medium tracking-[-0.045em] uppercase">Download</h2>
            <div className="mt-12 grid grid-cols-1 gap-10 min-[481px]:mt-[70px] min-[481px]:grid-cols-2 min-[801px]:grid-cols-3 min-[801px]:gap-12">
            {DOWNLOADS.map(({ name, description, beta, options }) => (
              <div className="border-t border-rule pt-5" key={name}>
                <p className="text-base "><span className="text-ink">{name}{beta && ' (beta)'}.</span> {description}</p>
                <div className="mt-6 flex flex-wrap gap-2 [&_a]:inline-flex [&_a]:items-center [&_a]:gap-2 [&_a]:rounded-full [&_a]:bg-paper [&_a]:px-3.5 [&_a]:py-2.5 [&_a]:text-sm [&_a]:text-ink [&_a]:no-underline [&_a:hover]:text-accent [&_small]:text-[11px] [&_small]:">
                  {options.map(({ id, label }) => (
                    <a key={id} href={`/api/download/${id}`}>
                      {label}
                      {sizes[id] && <small>{(sizes[id]! / 1e6).toFixed(1)} MB</small>}
                    </a>
                  ))}
                </div>
              </div>
            ))}
            </div>
            {downloadFailed && <p role="alert" className="mt-6 text-ink">Downloads are temporarily unavailable. Please try again shortly.</p>}
          </section>
          <div className="px-2 pb-[38px] sm:px-[clamp(24px,4vw,80px)]">
            {/* <div className="flex flex-col items-start justify-between gap-8 min-[801px]:flex-row min-[801px]:items-center">
              <div className="flex items-center gap-4 min-[481px]:gap-6 [&_img]:size-[58px] [&_img]:rounded-[14px] [&_img]:object-cover min-[481px]:[&_img]:size-[76px] min-[481px]:[&_img]:rounded-[18px] [&_p]:text-[clamp(25px,2.4vw,40px)] [&_p]:leading-[1.1] [&_p]:tracking-[-0.04em]">
                <img src="/icon.png" alt="" />
                <p>Make room for your next idea.</p>
              </div>
              <div className="flex flex-wrap items-center gap-2.5 [&_a]:whitespace-nowrap [&_a]:rounded-full [&_a]:bg-well [&_a]:px-5 [&_a]:py-[11px] [&_a]:text-lg [&_a]:text-ink [&_a]:no-underline [&_a:hover]:opacity-80 [&_a:last-child]:bg-ink [&_a:last-child]:text-paper">
                <a href="https://github.com/govijr/vibe">GitHub</a>
                <a href="#downloads">↓ Download</a>
              </div>
            </div> */}
            <div className="mt-14 flex flex-wrap items-center gap-x-5 gap-y-4 font-mono text-[13px] min-[481px]:mt-[90px] min-[481px]:flex-nowrap min-[481px]:gap-6 min-[801px]:mt-[130px] [&_a]:text-inherit [&_a]:no-underline [&_a:hover]:underline">
              <a className="font-sans wordmark text-2xl" href="#top">VIBE</a>
              <span className="h-px min-w-8 flex-1 bg-rule" aria-hidden="true" />
              <a href="#demos">Demos</a>
              <a href="https://github.com/govijr/vibe">GitHub</a>
              <span>© govi 2026</span>
            </div>
          </div>
        </footer>
    </>
  )
}


// import { useEffect, useRef, useState, type PointerEvent } from 'react'

// const EXTENSIONS = 'https://github.com/govijr/gx-extensions'

// const COL = 'mx-auto w-full max-w-[640px] px-6 sm:px-8'

// const BUILDING: { title: string; body: React.ReactNode }[] = [
//   {
//     title: 'Code editor.',
//     body: 'Syntax highlighting, fast search across the project, and a file tree that follows the agent’s edits as they land.',
//   },
//   {
//     title: 'Terminals.',
//     body: 'Real terminals on alacritty’s engine. Run starts your project in its own tab and hands any crash back to the agent in one click.',
//   },
//   {
//     title: 'Git changes.',
//     body: (
//       <>
//         See every change as it happens, then stage, commit and push from the side panel. Each task gets its own worktree on a <code>gx/…</code> branch, so several agents can work at
//         once.
//       </>
//     ),
//   },
//   {
//     title: 'Agents.',
//     body: (
//       <>
//         Pick <a href="https://fx.sh">fx</a>, <a href="https://opencode.ai">OpenCode</a>, Claude Code or Codex for each conversation. vibe speaks the Agent Client Protocol, so every
//         agent gets the same tools.
//       </>
//     ),
//   },
//   {
//     title: 'Split panes.',
//     body: 'Side by side or stacked, each with its own agent, folder, terminals and browser. Dock any tool left, right or bottom.',
//   },
//   {
//     title: 'Browser.',
//     body: 'A real web view the agent can drive. It opens pages, reads them and clicks through flows while you watch.',
//   },
//   {
//     title: 'iOS and Android simulators.',
//     body: 'Run your app on a device next to your code, and let the agent check its work with screenshots.',
//   },
//   {
//     title: 'Remote over SSH.',
//     body: 'Work on any machine you can reach over SSH as if it were local. Save profiles, and your Tailscale devices show up on their own.',
//   },
//   {
//     title: 'Extensions.',
//     body: (
//       <>
//         Make vibe your own, like you would VS Code. Install extensions from the catalog, write your own in a few lines, or ask the agent to{' '}
//         <a href={EXTENSIONS}>build one for you</a>. Every extension works with every agent.
//       </>
//     ),
//   },
//   {
//     title: 'Keyboard first.',
//     body: (
//       <>
//         <kbd>⌘K</kbd> finds anything, <kbd>⌘N</kbd> starts a conversation, <kbd>⌘O</kbd> opens a folder. <code>@</code> attaches files, <code>/</code> runs commands, and images
//         paste straight into the prompt.
//       </>
//     ),
//   },
//   {
//     title: 'Small, fast, yours.',
//     body: 'About 20 MB, written in Rust and drawn on the GPU. No Electron. Light, dark, seven presets, or your own theme from three colours.',
//   },
// ]

// type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'

// const DOWNLOADS: { id: Platform; name: string; detail: string; icon: 'mac' | 'windows' | 'linux' }[] = [
//   { id: 'mac-arm', name: 'Mac', detail: 'Apple silicon', icon: 'mac' },
//   { id: 'mac-intel', name: 'Mac', detail: 'Intel', icon: 'mac' },
//   { id: 'windows', name: 'Windows', detail: 'x64', icon: 'windows' },
//   { id: 'appimage', name: 'Linux', detail: 'AppImage', icon: 'linux' },
//   { id: 'deb', name: 'Linux', detail: '.deb', icon: 'linux' },
// ]

// function PlatformIcon({ name }: { name: 'mac' | 'windows' | 'linux' }) {
//   if (name === 'linux') return <img className="platform-icon" src="/linux.svg" alt="" />
//   return (
//     <svg className="platform-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
//       {name === 'windows' ? <path d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z" /> : (
//         <path d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.338 2.25-1.273 3.714 1.338.104 2.715-.688 3.559-1.701" />
//       )}
//     </svg>
//   )
// }

// function Wordmark() {
//   const frame = useRef<HTMLDivElement>(null)
//   const drag = useRef<{ x: number; size: number; width: number } | null>(null)
//   const [size, setSize] = useState<number | null>(null)
//   const [resizing, setResizing] = useState(false)
//   const [dimensions, setDimensions] = useState({ width: 0, height: 0 })
//   const [glyphs, setGlyphs] = useState<{ letter: string; left: number; width: number; top: number; height: number }[]>([])

//   useEffect(() => {
//     let active = true
//     void document.fonts.load('500 1000px "Vibe Display"').then(() => {
//       const context = document.createElement('canvas').getContext('2d')
//       if (!context || !active) return
//       context.font = '500 1000px "Vibe Display"'
//       const measured = Array.from('VIBE', (letter) => ({ letter, metrics: context.measureText(letter) }))
//       const top = Math.max(...measured.map(({ metrics }) => metrics.actualBoundingBoxAscent))
//       const bottom = Math.max(...measured.map(({ metrics }) => metrics.actualBoundingBoxDescent))
//       setGlyphs(measured.map(({ letter, metrics }) => ({
//         letter, left: -metrics.actualBoundingBoxLeft,
//         width: metrics.actualBoundingBoxLeft + metrics.actualBoundingBoxRight,
//         top, height: top + bottom,
//       })))
//     })
//     return () => { active = false }
//   }, [])

//   useEffect(() => {
//     const element = frame.current
//     if (!element || !resizing) return
//     const observer = new ResizeObserver(() => setDimensions({ width: element.offsetWidth, height: element.offsetHeight }))
//     observer.observe(element)
//     return () => observer.disconnect()
//   }, [resizing])

//   const updateSize = (next: number) => {
//     const element = frame.current
//     if (!element) return
//     const currentSize = parseFloat(getComputedStyle(element.querySelector('.mark-text')!).fontSize)
//     const maxSize = currentSize * ((element.parentElement?.clientWidth ?? window.innerWidth) - 16) / element.offsetWidth
//     setSize(Math.max(40, Math.min(next, maxSize)))
//   }

//   const startResize = (event: PointerEvent<HTMLButtonElement>) => {
//     const element = frame.current
//     if (!element) return
//     event.preventDefault()
//     event.currentTarget.setPointerCapture(event.pointerId)
//     drag.current = { x: event.clientX, size: parseFloat(getComputedStyle(element.querySelector('.mark-text')!).fontSize), width: element.offsetWidth }
//     setDimensions({ width: element.offsetWidth, height: element.offsetHeight })
//     setResizing(true)
//   }

//   return (
//     <div className="wordmark-container mb-[clamp(48px,7vh,76px)] flex justify-start [--mark-size:clamp(58px,16vw,88px)] min-[761px]:[--mark-size:clamp(58px,6.5vw,100px)]">
//       <div ref={frame} className={`mark-frame${resizing ? ' is-resizing' : ''}`}>
//         <a className="mark-link" href="/" aria-label="vibe home">
//           <span className="mark-text" style={size === null ? undefined : { fontSize: `${size/2}px` }} aria-hidden="true">
//             {glyphs.length ? glyphs.map(({ letter, left, width, top, height }) => (
//               <span className="mark-letter" key={letter}>
//                 <svg viewBox={`${left} ${-top} ${width} ${height}`} style={{ width: `${width / height}em` }} aria-hidden="true">
//                   <text x="0" y="0" fontFamily="Vibe Display" fontWeight="500" fontSize="1000">{letter}</text>
//                 </svg>
//               </span>
//             )) : Array.from('VIBE', (letter) => <span className="mark-letter" key={letter}>{letter}</span>)}
//           </span>
//         </a>
//         <span className="mark-handle top-left" aria-hidden="true" />
//         <span className="mark-handle top-right" aria-hidden="true" />
//         <span className="mark-handle bottom-left" aria-hidden="true" />
//         <button className="mark-handle mark-resize bottom-right" type="button" aria-label="Resize wordmark; use left and right arrow keys"
//           onPointerDown={startResize}
//           onPointerMove={(event) => {
//             if (!drag.current) return
//             updateSize(drag.current.size * (drag.current.width + event.clientX - drag.current.x) / drag.current.width)
//           }}
//           onPointerUp={() => { drag.current = null; setResizing(false) }}
//           onPointerCancel={() => { drag.current = null; setResizing(false) }}
//           onLostPointerCapture={() => { drag.current = null; setResizing(false) }}
//           onKeyDown={(event) => {
//             if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
//             event.preventDefault()
//             const current = parseFloat(getComputedStyle(frame.current!.querySelector('.mark-text')!).fontSize)
//             updateSize(current + (event.key === 'ArrowRight' ? 4 : -4))
//           }} />
//         {resizing && <span className="mark-size-label">{dimensions.width} × {dimensions.height}</span>}
//       </div>
//     </div>
//   )
// }

// export default function App() {
//   const [sizes, setSizes] = useState<Partial<Record<Platform, number>>>({})
//   useEffect(() => {
//     const controller = new AbortController()
//     fetch('/api/download', { signal: controller.signal })
//       .then((response) => response.ok ? response.json() : Promise.reject())
//       .then((release: { sizes?: Partial<Record<Platform, number>> }) => setSizes(release.sizes ?? {}))
//       .catch(() => { /* Downloads still work if metadata is unavailable. */ })
//     return () => controller.abort()
//   }, [])

//   useEffect(() => {
//     document.documentElement.setAttribute('data-theme', 'light')
//     // Old invite links now lead to the public downloads and no longer need their token.
//     if (/^\/invite\/?$/.test(window.location.pathname)) window.history.replaceState(null, '', '/')
//   }, [])

//   const downloadFailed = new URLSearchParams(window.location.search).get('error') === 'download'

//   return (
//     <main className="landing">
//       <header className="grid gap-[10px] min-[761px]:min-h-[min(780px,100svh)] min-[761px]:grid-cols-[minmax(360px,0.78fr)_minmax(0,1.22fr)]">
//         <div className="flex min-h-[490px] flex-col justify-between overflow-hidden min-[761px]:min-h-0 min-[761px]:p-[clamp(36px,5vw,76px)]">
//           <div className="my-auto py-7 min-[761px]:py-9">
//             <Wordmark />
//             <h1 className="max-w-[520px] text-[clamp(30px,7vw,42px)] leading-[1.1] font-medium tracking-[-0.045em] text-balance min-[761px]:text-5xl">
//               {/* One quiet place to build software.<br />
//               <span className="">Your code, tools and agents, together.</span> */}
//               The Vibe Development Environment.
//             </h1>
//             <div className="mt-8 flex flex-wrap gap-[10px]">
//               <a className="inline-flex min-h-12 items-center justify-center gap-[9px] rounded-full bg-[#141714] px-5 text-[16px] tracking-[-0.02em] text-white no-underline transition-[background-color,transform] duration-150 hover:-translate-y-px hover:bg-[#363a36] focus-visible:outline-2 focus-visible:outline-offset-3 focus-visible:outline-[#111]" href="#downloads"><span className="text-[23px] leading-none" aria-hidden="true">
//                 Download ↓</span>
//                 </a>
//               <a className="inline-flex min-h-12 items-center justify-center gap-[9px] rounded-full bg-[#141714] px-5 text-[16px] tracking-[-0.02em] text-white no-underline transition-[background-color,transform] duration-150 hover:-translate-y-px hover:bg-[#363a36] focus-visible:outline-2 focus-visible:outline-offset-3 focus-visible:outline-[#111]" href="#downloads"><span className="text-[23px] leading-none" aria-hidden="true">
//               Star ★</span>
//                 </a>
//               {/* <a className="inline-flex min-h-12 items-center justify-center gap-[9px] rounded-full bg-[#e5e6e3] px-5 text-[16px] tracking-[-0.02em] text-[#4f534f] no-underline transition-colors duration-150 hover:bg-[#dadbd7] hover:text-[#111] focus-visible:outline-2 focus-visible:outline-offset-3 focus-visible:outline-[#111]" href="#inside-heading">Explore vibe <span aria-hidden="true">↗</span></a> */}
//             </div>
//           </div>
//           {/* <p className="text-[13px] leading-[1.5] text-[#545854]">Built for the way you work. <span className="block text-[#858985]">macOS, Windows &amp; Linux.</span></p> */}
//         </div>
//         <figure className="flex min-h-[280px] items-center justify-start overflow-hidden 
//         [background:radial-gradient(ellipse_at_4%_88%,#e4f56e_0%,transparent_48%),radial-gradient(ellipse_at_92%_85%,#fe322c_0%,transparent_53%),linear-gradient(105deg,#88d9f4_0%,#a5a6eb_24%,#f5b8cd_48%,#ffed9b_69%,#fa853d_100%)] min-[761px]:min-h-0 min-[761px]:py-[clamp(28px,4vw,68px)] min-[761px]:pl-[clamp(28px,4vw,68px)]">
//           <video src="/plain-app-demo-without-bg.mp4" poster="/shots/plain-app-demo-poster.jpg"
//             className="block h-auto w-[115%] max-w-none flex-none rounded-[9px] bg-[#111] shadow-[0_28px_65px_rgba(49,31,65,0.28),0_0_0_1px_rgba(0,0,0,0.16)] min-[761px]:w-[120%]"
//             autoPlay muted loop playsInline preload="metadata"
//             aria-label="vibe with a code editor, terminals, git changes, a browser and an agent in one window"
//           />
//         </figure>
//       </header>

//       <div className={COL}>
//         <section className="mt-16 space-y-4 sm:mt-20" aria-label="About vibe">
//           <p>Building software means a dozen windows: an editor, terminals, a git client, a browser, simulators, and an agent that needs to reach all of them.</p>
//           <p className="text-muted">vibe brings them into one quiet window. Write code, run it, review changes and try it in a browser or on a phone, with your agent working alongside you.</p>
//           <p className="text-muted">Bring the agent you already use. No account, and nothing passes through our servers.</p>
//         </section>

//         <section className="mt-20 sm:mt-24" aria-labelledby="inside-heading">
//           <h2 id="inside-heading" className="mb-7 font-medium text-ink">What’s inside</h2>
//           <ul className="space-y-5">
//             {BUILDING.map((feature) => (
//               <li key={feature.title}>
//                 <h3 className="font-medium text-ink">{feature.title}</h3>
//                 <p className="text-muted">{feature.body}</p>
//               </li>
//             ))}
//           </ul>
//         </section>

//         <section className="mt-20 sm:mt-24" aria-labelledby="expect-heading">
//           <h2 id="expect-heading" className="mb-4 font-medium text-ink">What to expect</h2>
//           <p className="text-muted">It’s early: things will change, and some will break. Windows and Linux builds are in beta and may have rough edges.</p>
//         </section>

//         <section id="downloads" className="mt-20 scroll-mt-8 text-center sm:mt-24" aria-labelledby="download-heading">
//           <h2 id="download-heading" className="font-medium wordmark uppercase">Download</h2>
//           <div className="mt-6 flex flex-wrap justify-center gap-2" aria-label="Download vibe">
//             {DOWNLOADS.map(({ id, name, detail, icon }) => (
//               <a key={id} className={`download-button ${id === 'mac-arm' ? 'download-button-primary' : ''}`} href={`/api/download/${id}`}>
//                 <PlatformIcon name={icon} />
//                 <span>{name}</span>
//                 <span className="download-detail">{detail}{sizes[id] ? ` · ${(sizes[id]! / 1e6).toFixed(1)} MB` : ''}</span>
//                 <span aria-hidden="true">↓</span>
//               </a>
//             ))}
//           </div>
//           <p className="mt-4 text-[13px] text-muted">Windows and Linux builds are in beta.</p>
//           {downloadFailed && <p role="alert" className="mt-3 text-sm">Downloads are temporarily unavailable. Please try again shortly.</p>}
//         </section>

//         <footer className="mt-24 border-t border-rule py-8 text-sm text-muted">
//           <span>Vibe · @ govi 2026</span>
//         </footer>
//       </div>
//     </main>
//   )
// }
