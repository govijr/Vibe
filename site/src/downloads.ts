import { useEffect, useState } from 'react'

export type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'

const releaseBase = 'https://github.com/govijr/Vibe/releases/download/v0.2.6'
const files: Record<Platform, string> = {
  'mac-arm': 'gx-0.2.6-macos-arm64.dmg',
  'mac-intel': 'gx-0.2.6-macos-x64.dmg',
  windows: 'gx-win-x64-Setup.exe',
  appimage: 'gx-linux-x64.AppImage',
  deb: 'gx-0.2.6-linux-x64.deb',
}

type Download = { url: string; size?: number }
type Downloads = Record<Platform, Download>
const fallback = Object.fromEntries(
  Object.entries(files).map(([platform, file]) => [platform, { url: `${releaseBase}/${file}` }]),
) as Downloads

/** Use the latest published assets, with working 0.2.6 links if GitHub's API is unavailable. */
export function useDownloads(): Downloads {
  const [downloads, setDownloads] = useState(fallback)

  useEffect(() => {
    const controller = new AbortController()
    fetch('https://api.github.com/repos/govijr/Vibe/releases/latest', { signal: controller.signal })
      .then((response) => response.ok ? response.json() : Promise.reject())
      .then((release: { tag_name: string; assets: { name: string; browser_download_url: string; size: number }[] }) => {
        const version = /^v(\d+\.\d+\.\d+)$/.exec(release.tag_name)?.[1]
        if (!version || !Array.isArray(release.assets)) return
        const next = { ...fallback }
        for (const [platform, filename] of Object.entries(files) as [Platform, string][]) {
          const asset = release.assets.find((item) => item.name === filename.replace('0.2.6', version))
          if (asset) next[platform] = { url: asset.browser_download_url, size: asset.size }
        }
        setDownloads(next)
      })
      .catch(() => { /* Keep the fallback links. */ })
    return () => controller.abort()
  }, [])
  return downloads
}
