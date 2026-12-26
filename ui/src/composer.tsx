// One message box for Chat and Code: the text on top, what it is sent with below it, and where you are under it.
import type { ComponentChildren } from 'preact'
import { useEffect, useRef, useState } from 'preact/hooks'
import { type Models } from './api'
import { use } from './engine'
import { go, isAdmin, theEngine, useGet, useStore } from './store'

export const P = {
  plus: 'M12 5v14M5 12h14', up: 'M12 19V5M6 11l6-6 6 6', stop: 'M7 7h10v10H7z', down: 'M7 10l5 5 5-5',
  mic: 'M12 4a3 3 0 00-3 3v5a3 3 0 006 0V7a3 3 0 00-3-3zM6 11a6 6 0 0012 0M12 17v3',
  clip: 'M21 11l-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l9-9a3.7 3.7 0 0 1 5.2 5.2l-9 9a1.8 1.8 0 0 1-2.6-2.6L15.5 6',
  copy: 'M9 9h11v11H9zM5 15H4V4h11v1', save: 'M6 3h9l4 4v14H6zM14 3v5h5', again: 'M4 12a8 8 0 108-8c-3 0-5 1.500-6.500 3.500M5 3v5h5',
}
export const Ico = ({ d, s = 16 }: { d: string; s?: number }) => <svg width={s} height={s} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={d} /></svg>

/** A button that opens a short list above itself. */
export function Menu({ label, name, kind = 'cbtn', children }: { label: ComponentChildren; name: string; kind?: string; children: ComponentChildren }) {
  const [open, setOpen] = useState(false)
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const out = (e: Event) => { if (!box.current?.contains(e.target as Node)) setOpen(false) }
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') setOpen(false) }
    addEventListener('pointerdown', out); addEventListener('keydown', esc)
    return () => { removeEventListener('pointerdown', out); removeEventListener('keydown', esc) }
  }, [open])
  return (
    <div class="cmenu" ref={box}>
      <button type="button" class={kind} aria-label={name} title={name} aria-expanded={open} onClick={() => setOpen(!open)}>{label}</button>
      {open && <div class="clist" onClick={() => setOpen(false)}>{children}</div>}
    </div>
  )
}

export function ModelPick() {
  const { overview, session } = useStore()
  const e = theEngine(overview)
  const models = useGet<Models>(isAdmin() ? '/models' : null)
  const name = e?.model?.name ?? 'No model'
  const label = <><span class="host">{session!.hostname} /</span><span class="mname2">{name}</span></>
  if (!isAdmin()) return <span class="cbtn flat">{label}</span>
  return (
    <Menu name="Choose the model" label={<>{label}<Ico d={P.down} s={14} /></>}>
      {(models.data?.installed ?? []).filter((m) => m.kind === 'main' && m.engine).map((m) => <button key={m.id} type="button" onClick={() => e && use(m, e)}><span class="fill">{m.name}</span>{m.id === e?.model?.id && '✓'}</button>)}
      <button type="button" onClick={() => go('/models')}>Get more models</button>
      <p>Switching reloads the engine, which takes a few minutes.</p>
    </Menu>
  )
}

export const Ring = ({ part }: { part: number }) => <svg width="16" height="16" viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="7.500" fill="none" stroke="var(--ctl)" stroke-width="3" /><circle cx="10" cy="10" r="7.500" fill="none" stroke="var(--halo)" stroke-width="3" stroke-dasharray={`${Math.max(part, 0.04) * 47} 47`} transform="rotate(-90 10 10)" /></svg>
