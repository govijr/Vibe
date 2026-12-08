import { useLayoutEffect, useRef, useState } from 'react'
import { redTileFrames } from './redTileFrames'
import './pixel-hero.css'

const RED = '#e90c11'
const PAPER = '#f7f7f7'
const POSTER = '/shots/plain-app-demo-poster.jpg'
const TILE_WIDTH = 856
const TILE_HEIGHT = 342
const COLUMNS = 48
const SEAM = 79
const TILE_END = 442
const DEMO_START = 1783
const DEMO_END = 2383
const DEMO_GRID = 4
const DEMO_BAND = 9

function drawTiles(ctx: CanvasRenderingContext2D, top: number, mask: string) {
  const bits = atob(mask)
  const size = TILE_WIDTH / COLUMNS
  ctx.fillStyle = PAPER
  ctx.fillRect(0, 0, TILE_WIDTH, TILE_HEIGHT)
  ctx.fillStyle = RED
  for (let i = 0; i < bits.length * 8; i++) {
    if (!(bits.charCodeAt(i >> 3) & (1 << (i % 8)))) continue
    const x = Math.round((i % COLUMNS) * size)
    const y = top / 4 + Math.floor(i / COLUMNS) * size
    const bottom = Math.round(y + size)
    const start = Math.max(SEAM, Math.round(y))
    if (bottom > start) ctx.fillRect(x, start, Math.round(x / size + 1) * size - x + 0.5, bottom - start)
  }
}

function tileNoise(column: number, row: number) {
  return ((Math.imul(column + 1, 83492791) ^ Math.imul(row + 1, 73856093)) >>> 0) / 4294967296
}

function drawDemoReveal(ctx: CanvasRenderingContext2D, progress: number) {
  const { width, height } = ctx.canvas
  const columns = width / DEMO_GRID
  const rows = height / DEMO_GRID
  ctx.clearRect(0, 0, width, height)

  // The reveal climbs up from the middle with a rounded, stippled leading edge.
  for (let column = 0; column < columns; column++) {
    const x = column * DEMO_GRID
    const curve = 12 * Math.pow(Math.abs((column + 0.5) / columns * 2 - 1), 1.6)
    const edge = rows + curve - progress * (rows + 12 + DEMO_BAND)
    const solid = Math.max(0, Math.min(rows, Math.floor(edge)))
    ctx.fillStyle = RED
    ctx.fillRect(x, 0, DEMO_GRID, solid * DEMO_GRID)

    for (let row = solid; row < Math.min(rows, edge + DEMO_BAND); row++) {
      const y = row * DEMO_GRID
      const amount = Math.min(1, (row + 0.5 - edge) / DEMO_BAND)
      const noise = tileNoise(column, row)
      if (noise > amount) {
        ctx.fillStyle = RED
        ctx.fillRect(x, y, DEMO_GRID, DEMO_GRID)
      } else if (noise < 0.24) {
        ctx.fillStyle = PAPER
        ctx.fillRect(x, y, DEMO_GRID - 1, DEMO_GRID - 1)
      }
    }
  }
}

export default function PixelHero({ href, label }: { href: string; label: string }) {
  const stage = useRef<HTMLDivElement>(null)
  const tiles = useRef<HTMLCanvasElement>(null)
  const dither = useRef<HTMLCanvasElement>(null)
  const demo = useRef<HTMLVideoElement>(null)
  const [playing, setPlaying] = useState(false)
  const [failed, setFailed] = useState(false)

  useLayoutEffect(() => {
    const root = stage.current
    const video = demo.current
    const tileContext = tiles.current?.getContext('2d')
    const demoContext = dither.current?.getContext('2d')
    const motion = window.matchMedia('(prefers-reduced-motion: reduce)')
    if (!root || !video || motion.matches) return
    if (!tileContext || !demoContext) {
      void video.play().catch(() => {})
      return
    }

    let frameId = 0
    let tileFrame = -1
    const start = performance.now()
    const showDemo = () => {
      root.classList.remove('is-animating', 'is-filling')
    }
    const stopForReducedMotion = () => {
      if (!motion.matches) return
      cancelAnimationFrame(frameId)
      showDemo()
      video.pause()
    }
    const tick = (now: number) => {
      const elapsed = now - start
      if (elapsed >= DEMO_END) {
        showDemo()
        void video.play().catch(() => {})
        return
      }

      if (elapsed < TILE_END) {
        let next = Math.max(0, tileFrame)
        while (next + 1 < redTileFrames.length && redTileFrames[next + 1][0] <= elapsed) next++
        if (tileFrame !== next) {
          tileFrame = next
          const [, top, mask] = redTileFrames[next]
          drawTiles(tileContext, top, mask)
        }
      } else {
        root.classList.remove('is-filling')
      }

      if (elapsed >= DEMO_START) {
        drawDemoReveal(demoContext, (elapsed - DEMO_START) / (DEMO_END - DEMO_START))
      }
      frameId = requestAnimationFrame(tick)
    }

    demoContext.fillStyle = RED
    demoContext.fillRect(0, 0, demoContext.canvas.width, demoContext.canvas.height)
    root.classList.add('is-animating', 'is-filling')
    motion.addEventListener('change', stopForReducedMotion)
    tick(start)

    return () => {
      cancelAnimationFrame(frameId)
      motion.removeEventListener('change', stopForReducedMotion)
      showDemo()
    }
  }, [])

  const togglePlayback = () => {
    const video = demo.current
    if (!video) return
    if (video.paused) {
      if (video.ended) video.currentTime = 0
      void video.play().catch(() => {})
    } else {
      video.pause()
    }
  }

  return (
    <div className="pixel-stage" ref={stage}>
      <div className="pixel-field" aria-hidden="true" />
      <canvas className="pixel-tiles" ref={tiles} width={TILE_WIDTH} height={TILE_HEIGHT} aria-hidden="true" />
      <a className="pixel-mark" href={href} aria-label={label}>
        <span className="pixel-mark-letters" aria-hidden="true">
          {Array.from('VIBE', (letter) => <span key={letter}>{letter}</span>)}
        </span>
      </a>
      <div className="pixel-demo-area">
        <div className="pixel-demo">
          <video ref={demo} src="/plain-app-demo-without-bg.mp4" poster={POSTER} preload="none"
            muted playsInline aria-label="VIBE app demo"
            onPlay={() => setPlaying(true)} onPause={() => setPlaying(false)}
            onEnded={() => setPlaying(false)} onError={() => setFailed(true)} />
          <canvas className="pixel-demo-mask" ref={dither} width="480" height="320" aria-hidden="true" />
          {!failed && <button className="pixel-demo-toggle" type="button" onClick={togglePlayback}
            aria-label={playing ? 'Pause app demo' : 'Play app demo'}>
            <span className={playing ? 'pixel-pause-icon' : 'pixel-play-icon'} aria-hidden="true" />
          </button>}
        </div>
      </div>
    </div>
  )
}
