function hslToHex(hue: number, saturation: number, lightness: number): string {
  const s = saturation / 100
  const l = lightness / 100
  const channel = (offset: number) => {
    const k = (offset + hue / 30) % 12
    const value = l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1))
    return Math.round(value * 255).toString(16).padStart(2, '0')
  }
  return `#${channel(0)}${channel(8)}${channel(4)}`
}

function luminance(hex: string): number {
  const channels = [1, 3, 5].map((offset) => {
    const value = parseInt(hex.slice(offset, offset + 2), 16) / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  })
  return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722
}

export function randomPalette(): [string, string, string] {
  const hue = Math.random() * 360
  const textHue = (hue + (Math.random() * 100 - 50) + 360) % 360
  const darkBackground = Math.random() < 0.5
  const background = hslToHex(hue, 20 + Math.random() * 55, darkBackground ? 5 + Math.random() * 7 : 92 + Math.random() * 6)
  const foreground = hslToHex(textHue, 15 + Math.random() * 40, darkBackground ? 93 + Math.random() * 6 : 4 + Math.random() * 7)
  const accentHue = (hue + 60 + Math.random() * 240) % 360
  const accentSaturation = 65 + Math.random() * 30
  let accentLightness = darkBackground ? 72 : 35
  let accent = hslToHex(accentHue, accentSaturation, accentLightness)
  while ((Math.max(luminance(background), luminance(accent)) + 0.05) / (Math.min(luminance(background), luminance(accent)) + 0.05) < 4.5) {
    accentLightness += darkBackground ? 1 : -1
    accent = hslToHex(accentHue, accentSaturation, accentLightness)
  }
  return [background, foreground, accent]
}

