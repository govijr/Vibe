import { useEffect, useState } from 'react'

const EXTENSIONS = 'https://github.com/govijr/gx-extensions'
const COL = 'mx-auto w-full max-w-[720px]'

const BUILDING: { title: string; body: React.ReactNode }[] = [
  {
    title: 'Code editor.',
    body: 'Syntax highlighting, fast search across the project, and a file tree that follows the agent’s edits as they land.',
  },
  {
    title: 'Terminals.',
    body: 'Real terminals on alacritty’s engine. Run starts your project in its own tab and hands any crash back to the agent in one click.',
  },
  {
    title: 'Git changes.',
    body: (
      <>
        See every change as it happens, then stage, commit and push from the side panel. Each task gets its own worktree on a <code>gx/…</code> branch, so several agents can work at
        once.
      </>
    ),
  },
  {
    title: 'Agents.',
    body: (
      <>
        Pick <a href="https://fx.sh">fx</a>, <a href="https://opencode.ai">OpenCode</a>, Claude Code or Codex for each conversation. vibe speaks the Agent Client Protocol, so every
        agent gets the same tools.
      </>
    ),
  },
  {
    title: 'Split panes.',
    body: 'Side by side or stacked, each with its own agent, folder, terminals and browser. Dock any tool left, right or bottom.',
  },
  {
    title: 'Browser.',
    body: 'A real web view the agent can drive. It opens pages, reads them and clicks through flows while you watch.',
  },
  {
    title: 'iOS and Android simulators.',
    body: 'Run your app on a device next to your code, and let the agent check its work with screenshots.',
  },
  {
    title: 'Remote over SSH.',
    body: 'Work on any machine you can reach over SSH as if it were local. Save profiles, and your Tailscale devices show up on their own.',
  },
  {
    title: 'Extensions.',
    body: (
      <>
        Make vibe your own, like you would VS Code. Install extensions from the catalog, write your own in a few lines, or ask the agent to{' '}
        <a href={EXTENSIONS}>build one for you</a>. Every extension works with every agent.
      </>
    ),
  },
  {
    title: 'Keyboard first.',
    body: (
      <>
        <kbd>⌘K</kbd> finds anything, <kbd>⌘N</kbd> starts a conversation, <kbd>⌘O</kbd> opens a folder. <code>@</code> attaches files, <code>/</code> runs commands, and images
        paste straight into the prompt.
      </>
    ),
  },
  {
    title: 'Small, fast, yours.',
    body: 'About 20 MB, written in Rust and drawn on the GPU. No Electron. Light, dark, seven presets, or your own theme from three colours.',
  },
]

type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'

const DOWNLOADS: { id: Platform; name: string; detail: string; icon: 'mac' | 'windows' | 'linux' }[] = [
  { id: 'mac-arm', name: 'Mac', detail: 'Apple silicon', icon: 'mac' },
  { id: 'mac-intel', name: 'Mac', detail: 'Intel', icon: 'mac' },
  { id: 'windows', name: 'Windows', detail: 'x64', icon: 'windows' },
  { id: 'appimage', name: 'Linux', detail: 'AppImage', icon: 'linux' },
  { id: 'deb', name: 'Linux', detail: '.deb', icon: 'linux' },
]

function PlatformIcon({ name }: { name: 'mac' | 'windows' | 'linux' }) {
  if (name === 'linux') return <img className="platform-icon" src="/linux.svg" alt="" />
  return (
    <svg className="platform-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      {name === 'windows' ? <path d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z" /> : (
        <path d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.338 2.25-1.273 3.714 1.338.104 2.715-.688 3.559-1.701" />
      )}
    </svg>
  )
}

export default function AppPage() {
  const [sizes, setSizes] = useState<Partial<Record<Platform, number>>>({})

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
        <header className='mt-6 flex flex-col gap-3'>
          {/* <img src="/image.png" alt="govi" className="h-24" /> */}
          <h1 className="max-w-[650px] text-[clamp(36px,4.5vw,68px)] leading-[1.12] font-medium">
            The
            <a className="wordmark inline-block mx-2 text-accent no-underline" href="/" aria-label="vibe home">VIBE</a>
            {/* dont touch this comment, let it be there */}
            {/* <span className="sr-only">Vibe</span><span aria-hidden="true" className="inline-block h-[0.68em] w-[1.59em] bg-current align-[-0.04em] [mask:url('/vibe-script.svg')_center/contain_no-repeat]" />  */}
            Development Environment.
          </h1>

          <p>
            {/* A fast, native development environment built for you and your coding agents. */}
            Written in Rust and around 20 MB, Vibe brings your editor, terminal, browser, Git, and agents into one lightweight workspace. 
            Write code, run your app, review changes, and make it your own.
            {/* Everything you need to build, without slowing you down. */}
          </p>

          <a className="w-fit inline-flex items-center gap-7 bg-ink px-3 py-1.5 rounded-md text-xs text-paper
          no-underline hover:bg-accent hover:text-paper focus-visible:outline-2 focus-visible:outline-offset-5" href="#downloads">
            Download
          </a>

          <figure className="mt-6">
            <video
              className="block h-auto w-full bg-[#111]"
              src="/plain-app-demo-without-bg.mp4"
              autoPlay muted loop playsInline preload="metadata"
              width={3344} height={2160}
              aria-label="vibe with a code editor, terminals, git changes, a browser and an agent in one window"
            />
          </figure>
        </header>

        <div className={COL}>
          {/* <section className="mt-16 space-y-4 sm:mt-20" aria-label="About vibe">
          <p>Building software means a dozen windows: an editor, terminals, a git client, a browser, simulators, and an agent that needs to reach all of them.</p>
          <p className="text-muted">vibe brings them into one quiet window. Write code, run it, review changes and try it in a browser or on a phone, with your agent working alongside you.</p>
          <p className="text-muted">Bring the agent you already use. No account, and nothing passes through our servers.</p>
        </section> */}

          <section className="mt-20 sm:mt-24" aria-labelledby="inside-heading">
            <h2 id="inside-heading" className="mb-7 font-medium text-ink">What’s inside</h2>
            <ul className="space-y-5">
              {BUILDING.map((feature) => (
                <li key={feature.title}>
                  <h3 className="font-medium text-ink">{feature.title}</h3>
                  <p className="text-muted">{feature.body}</p>
                </li>
              ))}
            </ul>
          </section>

          <section className="mt-20 sm:mt-24" aria-labelledby="expect-heading">
            <h2 id="expect-heading" className="mb-4 font-medium text-ink">What to expect</h2>
            <p className="text-muted">It’s early: things will change, and some will break. Windows and Linux builds are in beta and may have rough edges.</p>
          </section>

          <section id="downloads" className="mt-20 scroll-mt-8 sm:mt-24" aria-labelledby="download-heading">
            <h2 id="download-heading" className="font-medium text-center text-[clamp(2.5rem,11vw,8rem)] wordmark uppercase">Download</h2>
            <div className="mt-6 flex flex-wrap gap-2" aria-label="Download vibe">
              {DOWNLOADS.map(({ id, name, detail, icon }) => (
                <a key={id} className={`group inline-flex min-h-[42px] items-center gap-[7px] border px-3 py-1.5 rounded-md text-xs no-underline 
              transition-colors hover:border-accent hover:bg-accent hover:text-paper focus-visible:outline-2 focus-visible:outline-offset-3 
              `}
                  href={`/api/download/${id}`}>
                  <PlatformIcon name={icon} />
                  <span>{name}</span>
                  <span className="text-muted group-hover:text-paper">{detail}{sizes[id] ? ` · ${(sizes[id]! / 1e6).toFixed(1)} MB` : ''}</span>
                  <span aria-hidden="true">↓</span>
                </a>
              ))}
            </div>
            <p className="mt-4 text-[13px] text-muted">Windows and Linux builds are in beta.</p>
            {downloadFailed && <p role="alert" className="mt-3 text-sm">Downloads are temporarily unavailable. Please try again shortly.</p>}
          </section>

          <footer className="mt-24 border-t border-rule py-8 text-sm text-muted">
            <span>Vibe · @ govi 2026</span>
          </footer>
        </div>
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
//               <span className="text-muted">Your code, tools and agents, together.</span> */}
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
