import { useEffect, useRef, type CSSProperties } from 'react'

/**
 * The recordings are macOS windows captured with a few pixels of desktop around them, so the
 * rounded corners show the wallpaper. Clip to the window's own shape: trim the edge, then round
 * the corners. Values are in source pixels, turned into percentages so they scale with the video.
 */
export function windowClip(width: number, height: number, edge = 5, radius = 50): CSSProperties {
  const x = (value: number) => `${(value / width) * 100}%`
  const y = (value: number) => `${(value / height) * 100}%`
  return { clipPath: `inset(${y(edge)} ${x(edge)} round ${x(radius)} / ${y(radius)})` }
}

/** A demo recording that loads and plays only while it is on screen. */
export default function FeatureVideo({ id, label, width, height }: { id: string; label: string; width: number; height: number }) {
  const video = useRef<HTMLVideoElement>(null)

  useEffect(() => {
    const element = video.current
    if (!element) return
    const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) {
        element.preload = 'auto'
        if (!reduceMotion) void element.play().catch(() => {})
      } else {
        element.pause()
      }
    }, { threshold: 0.25 })
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  return (
    <video
      ref={video}
      className="block h-auto w-full"
      style={windowClip(width, height)}
      src={`/demos/${id}.mp4`}
      poster={`/shots/demos/${id}.jpg`}
      width={width} height={height}
      muted loop playsInline preload="none"
      aria-label={label}
    />
  )
}
