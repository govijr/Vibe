// Tailwind class strings shared by the pretend gx window. Colours come from the
// --g-* variables Demo sets on its root (see the g-* colours in index.css).

export const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(' ')

// The root carries `group/win` and data-narrow when the window is small; style
// small-window cases with literal `group-data-[narrow]/win:` classes (Tailwind
// only generates classes it can read in the source, so never build them by
// concatenation).

export const menu = 'z-20 rounded-[10px] border border-g-line bg-g-menu p-[5px] shadow-[0_16px_40px_-12px_rgba(0,0,0,0.35)] animate-[g-fade_0.12s_ease-out]'
export const menuHead = 'px-2 pt-1.5 pb-1 text-[11px] font-medium text-g-faint'
export const menuFoot = 'mt-1 flex justify-between gap-2 border-t border-g-line px-2 pt-1.5 pb-0.5 text-[10.5px] text-g-faint'
export const menuSep = 'mx-1 my-[5px] h-px bg-g-line'
export const row = (sel: boolean) => cx('flex w-full items-center gap-2 rounded-md px-2 py-[5px] text-left whitespace-nowrap text-g-fg', sel && 'bg-g-hover')
export const tick = 'ml-auto text-g-accent'

export const link = 'cursor-pointer text-g-accent no-underline'
export const mono = 'font-mono text-[0.92em]'
export const pad = 'px-2.5 py-2'
export const caret = 'text-[10px] text-g-faint'
export const add = 'text-[11.5px] text-g-add tabular-nums'
export const del = 'text-[11.5px] text-g-del tabular-nums'
export const field = 'text-g-fg outline-none placeholder:text-g-faint'

export const statusColor: Record<string, string> = { M: 'text-g-mod', A: 'text-g-add', U: 'text-g-add' }
