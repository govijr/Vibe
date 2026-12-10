import type { ReactNode } from 'react'

export default function SiteLayout({ children }: { children: ReactNode }) {
  return (
    <div className="bg-paper font-sans font-medium text-ink">
      <main id="app">{children}</main>
    </div>
  )
}
