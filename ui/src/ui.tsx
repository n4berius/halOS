// The small parts every page is made of.
import type { ComponentChildren } from 'preact'
import { useEffect, useId, useRef, useState } from 'preact/hooks'
import { post, type EngineSummary, type Estimate, type Job } from './api'
import { bytes, date, duration, gib } from './format'
import { dismiss, explain, say, set, useStore } from './store'

type Kids = { children?: ComponentChildren }

// A button that shows it is working until its action is done, then shows the error if there is one.
export function Btn(p: Kids & {
  run: () => unknown
  kind?: 'p' | 'd' | 'link' | ''
  busy?: string
  done?: string
  disabled?: boolean
  label?: string
}) {
  const [busy, setBusy] = useState(false)
  const click = async () => {
    const r = p.run()
    if (!(r instanceof Promise)) return
    setBusy(true)
    try {
      await r
      if (p.done) say(p.done)
    } catch (e) {
      say(explain(e), true)
    }
    setBusy(false)
  }
  return (
    <button type="button" class={'b ' + (p.kind ?? '')} disabled={busy || p.disabled} onClick={click} aria-label={p.label}>
      {busy && <span class="spin" />}{busy ? p.busy ?? 'Working' : p.children}
    </button>
  )
}

// A form that keeps its error next to the button. `run` throws to show one.
export function Form(p: Kids & { run: () => Promise<unknown>; ok: string; busy?: string; disabled?: boolean; danger?: boolean; onCancel?: () => void; cancel?: string }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const live = useRef(true)
  useEffect(() => { live.current = true; return () => { live.current = false } }, [])
  const submit = async (e: Event) => {
    e.preventDefault()
    if (busy) return
    setBusy(true)
    setError('')
    try { await p.run() } catch (x) { if (live.current) setError(explain(x)) }
    if (live.current) setBusy(false)
  }
  return (
    <form class="c" onSubmit={submit}>
      {p.children}
      {error && <p class="err" role="alert">{error}</p>}
      <div class={'r' + (p.onCancel ? ' end' : '')}>
        {p.onCancel && <button type="button" class="b" disabled={busy} onClick={p.onCancel}>{p.cancel ?? 'Cancel'}</button>}
        <button class={'b ' + (p.danger ? 'd' : 'p')} disabled={busy || p.disabled}>{busy && <span class="spin" />}{busy ? p.busy ?? 'Working' : p.ok}</button>
      </div>
    </form>
  )
}

export function Field(p: { label: string; value: string; set: (v: string) => void; type?: 'text' | 'password' | 'email'; placeholder?: string; help?: string; auto?: string; focus?: boolean; required?: boolean; min?: number }) {
  const id = useId()
  return (
    <div class="f">
      <label for={id}>{p.label}</label>
      <input id={id} class="in" type={(p.type ?? 'text') as 'text'} value={p.value} placeholder={p.placeholder} autocomplete={(p.auto ?? 'off') as 'off'} autofocus={p.focus} aria-describedby={p.help ? id + '-help' : undefined}
        required={p.required ?? true} minLength={p.min} spellcheck={false} autocapitalize="off" onInput={(e) => p.set(e.currentTarget.value)} />
      {p.help && <span id={id + '-help'} class="mut sm">{p.help}</span>}
    </div>
  )
}

export function Dialog(p: Kids & { title: string; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => { ref.current?.showModal() }, [])
  return (
    <dialog ref={ref} class="pn" aria-label={p.title} onCancel={(e) => { e.preventDefault(); p.close() }}>
      <div class="c"><h2>{p.title}</h2>{p.children}</div>
    </dialog>
  )
}

/** On every model that was changed so that it no longer refuses. */
export const RemovedBanner = ({ children }: { children?: ComponentChildren }) => (
  <div class="note er removed" role="note"><b><span aria-hidden="true">⚠</span> WARNING: This model has had its refusals removed</b>{children}</div>
)

/** Stands before the name of a model whose removed refusals an admin has accepted. Who did, and when, shows on hover or a tap. */
export function RemovedMark({ accepted }: { accepted: { by?: string; at: number } | null }) {
  const [open, setOpen] = useState(false)
  const id = useId()
  return (
    <span class={'mark' + (open ? ' open' : '')}>
      <button type="button" aria-label="Refusals removed" aria-describedby={id} aria-expanded={open} onClick={() => setOpen(!open)} onBlur={() => setOpen(false)} onKeyDown={(e) => e.key === 'Escape' && setOpen(false)}>
        <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 2 1 21h22L12 2Zm-1 7h2v6h-2V9Zm0 8h2v2h-2v-2Z" /></svg>
      </button>
      <span class="tip" role="tooltip" id={id}><b>This model has had its refusals removed.</b> {accepted ? `Accepted${accepted.by ? ' by ' + accepted.by : ''} on ${date(accepted.at)}.` : 'Not accepted yet.'}</span>
    </span>
  )
}

export function AskHost() {
  const { ask } = useStore()
  const [yes, setYes] = useState(false)
  useEffect(() => setYes(false), [ask])
  if (!ask) return null
  const close = () => set({ ask: null })
  return (
    <Dialog key={ask.title} title={ask.title} close={close}>
      {ask.text && <p class="mut">{ask.text}</p>}
      {ask.removed && <RemovedBanner />}
      <Form ok={ask.ok} danger={ask.danger} disabled={!!ask.removed && !yes} onCancel={close} run={async () => { if (ask.removed && !ask.elsewhere) await post('/models/accept', { repo: ask.removed }); await ask.run(); close() }}>
        {ask.removed && <>
          <p>Its maker changed it so that it no longer turns requests down. It can write harmful, illegal, offensive or false things, and halOS doesn’t filter them. Everyone who can chat here or has an API key can use it while it runs.</p>
          <label class="radio"><input type="checkbox" checked={yes} onChange={(e) => setYes(e.currentTarget.checked)} /><span>I understand this and accept responsibility for how this model is used.</span></label>
        </>}
      </Form>
    </Dialog>
  )
}

export function Toasts() {
  const { toasts } = useStore()
  return (
    <div class="toasts" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} role={t.error ? 'alert' : undefined}>
          <span class="fill">{t.text}</span>
          {t.error && <button type="button" class="b" onClick={() => dismiss(t.id)}>Close</button>}
        </div>
      ))}
    </div>
  )
}

export const Chip = (p: Kids & { kind?: 'ok' | 'wa' | 'er' | 'in2' | '' }) => <span class={'ch ' + (p.kind ?? '')}>{p.children}</span>

export const Toggle = (p: { on: boolean; set: (v: boolean) => void; label: string; disabled?: boolean }) => (
  <button type="button" class="tg" role="switch" aria-checked={p.on} aria-label={p.label} disabled={p.disabled} onClick={() => p.set(!p.on)}><span><i /></span></button>
)

export function Tabs(p: { base: string; now: string; items: [string, ComponentChildren][]; label: string }) {
  const ref = useRef<HTMLElement>(null)
  const [more, setMore] = useState('')
  // A side fades where the row goes on, so that tabs beyond the edge aren't missed.
  const edges = () => {
    const row = ref.current
    if (row) setMore((row.scrollLeft > 1 ? ' more-left' : '') + (row.scrollLeft + row.clientWidth < row.scrollWidth - 1 ? ' more-right' : ''))
  }
  // On a phone the row scrolls, so bring the current tab into view.
  useEffect(() => {
    const row = ref.current, tab = row?.querySelector<HTMLElement>('[aria-current]')
    if (row && tab) row.scrollLeft = tab.offsetLeft - row.offsetLeft - (row.clientWidth - tab.clientWidth) / 2
    edges()
    addEventListener('resize', edges)
    return () => removeEventListener('resize', edges)
  }, [p.now, p.items.length])
  return <nav ref={ref} class={'tabs' + more} aria-label={p.label} onScroll={edges}>
    {p.items.map(([id, name]) => <a key={id} href={'#' + p.base + '/' + id} aria-current={p.now === id ? 'page' : undefined}>{name}</a>)}
  </nav>
}

export const Bar = (p: { part: number | null; label: string; kind?: 'paused' | 'failed' }) => (
  <div class={'bar' + (p.part === null ? ' any' : '') + (p.kind ? ' ' + p.kind : '')} role="progressbar" aria-label={p.label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={p.part === null ? undefined : Math.round(p.part * 100)}>
    <div style={{ width: (p.part ?? 0) * 100 + '%' }} />
  </div>
)

// Shown while a page has no data yet, or when it could not be loaded.
export function Wait(p: { error?: string; retry?: () => void }) {
  if (p.error) return <section class="pn c"><p class="err" role="alert">{p.error}</p>{p.retry && <Btn run={p.retry}>Try again</Btn>}</section>
  return <section class="pn r" role="status"><span class="spin" /><span class="mut">Loading</span></section>
}

// navigator.clipboard is missing on plain http, so fall back to a selected text field.
/** `by`: what was clicked. */
export async function copyText(text: string, by?: Element) {
  try {
    if (navigator.clipboard && isSecureContext) return await navigator.clipboard.writeText(text)
  } catch { /* use the fallback */ }
  const t = document.createElement('textarea')
  t.value = text
  t.readOnly = true
  t.style.cssText = 'position:fixed;top:0;left:0;opacity:0'
  // With a dialog open everything outside it is inert, so the field goes where the button is: one dialog may lie over
  // another.
  const host = by?.closest('dialog') ?? document.body
  const had = document.activeElement as HTMLElement | null
  host.append(t)
  t.select()
  const ok = document.execCommand('copy')
  t.remove()
  had?.focus()
  if (!ok) throw new Error('Your browser blocked copying. Select the text and copy it by hand.')
}
export function Copy({ text, label = 'Copy' }: { text: string; label?: string }) {
  const [done, setDone] = useState(false)
  return (
    <button type="button" class="b" onClick={(ev) => copyText(text, ev.currentTarget).then(() => { setDone(true); setTimeout(() => setDone(false), 2000) }, (e) => say(explain(e), true))}>
      <span aria-live="polite">{done ? 'Copied' : label}</span>
    </button>
  )
}
export const CopyLine = ({ text }: { text: string }) => <div class="r nw"><code class="mono box fill">{text}</code><Copy text={text} /></div>

// Text to paste somewhere, under the name of the place it goes, with Copy beside the name.
export const CodeBox = ({ name, text }: { name: string; text: string }) => (
  <div class="cbox">
    <div class="cbox-head"><span>{name}</span><Copy text={text} /></div>
    <pre tabIndex={0}>{text}</pre>
  </div>
)

// A page, or a part of one, with nothing in it yet: what it is for, and the next step.
export const Empty = (p: Kids & { title: string; icon: string; actions?: ComponentChildren }) => (
  <section class="zero">
    <svg width="36" height="36" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={p.icon} /></svg>
    <h2>{p.title}</h2>
    {p.children}
    {p.actions && <div class="r">{p.actions}</div>}
  </section>
)

// How a number went, as a small line under it. Gaps are where nothing was measured. The charts say it in words.
export function Spark({ values }: { values: (number | null)[] }) {
  if (values.filter((v) => v !== null).length < 2) return null
  const top = Math.max(1, ...values.map((v) => v ?? 0))
  let pen = 'M'
  const d = values.map((v, i) => {
    if (v === null) { pen = 'M'; return '' }
    const at = `${pen}${(i / (values.length - 1) * 100).toFixed(1)} ${(20 - v / top * 18).toFixed(1)}`
    pen = 'L'
    return at
  }).join('')
  return <svg class="spark" viewBox="0 0 100 22" preserveAspectRatio="none" aria-hidden="true"><path d={d} /></svg>
}

// ---- Memory and disk maps ----
const COLORS: Record<string, string> = {
  'Model': 'var(--s1)', 'Conversations': 'var(--s2)', 'Working memory': 'var(--s3)', 'NPU models': 'var(--s4)', 'halOS': 'var(--s6)', 'System reserve': 'var(--s5)', 'Free': 'var(--fr)',
}
export function Segments(p: { parts: { name: string; size: number; text: string; color?: string }[]; height: number; legend?: 'big' | 'small' }) {
  const parts = p.parts.filter((x) => x.size > 0)
  const total = parts.reduce((a, x) => a + x.size, 0) || 1
  const color = (x: { name: string; color?: string }) => x.color ?? COLORS[x.name] ?? 'var(--s5)'
  return (
    <>
      <div class="map" style={{ height: p.height + 'px' }} role="img" aria-label={parts.map((x) => x.name + ': ' + x.text).join(', ')}>
        {parts.map((x) => <div key={x.name} title={x.name + ': ' + x.text} style={{ width: (x.size / total) * 100 + '%', background: color(x) }} />)}
      </div>
      {p.legend === 'big' && <div class="r" style={{ gap: '14px 30px', alignItems: 'flex-start' }}>
        {parts.map((x) => <div key={x.name} class="r nw" style={{ gap: '9px', alignItems: 'flex-start' }}><span class="key" style={{ background: color(x), marginTop: '7px' }} /><div><div style={{ fontWeight: 700, fontSize: '18px' }}>{x.text}</div><div class="mut sm">{x.name}</div></div></div>)}
      </div>}
      {p.legend === 'small' && <div class="r sm" style={{ gap: '6px 22px' }}>
        {parts.map((x) => <span key={x.name} class="r nw" style={{ gap: '7px' }}><span class="key" style={{ background: color(x) }} /><span class="mut">{x.name}</span><b>{x.text}</b></span>)}
      </div>}
    </>
  )
}
export const MemoryMap = (p: { est: Estimate; height: number; legend?: 'big' | 'small' }) => (
  <Segments height={p.height} legend={p.legend} parts={p.est.segments.map((s) => ({ name: s.name, size: s.gib, text: s.name === 'halOS' ? bytes(s.gib * 2 ** 30) : gib(s.gib) }))} />
)
export const Fit = ({ est }: { est: Estimate }) => est.verdict === 'fits' ? <Chip kind="ok">Fits</Chip> : est.verdict === 'tight' ? <Chip kind="wa">Tight</Chip> : <Chip kind="er">Too big</Chip>

// ---- Words for states ----
const STATES: Record<EngineSummary['state'], [string, 'ok' | 'wa' | 'er' | 'in2' | '']> = {
  not_set_up: ['No model yet', ''], stopped: ['Stopped', ''], installing: ['Installing', 'in2'], starting: ['Starting', 'in2'], running: ['Running', 'ok'], asleep: ['Asleep', 'in2'], failed: ['Did not start', 'er'],
}
export const EngineChip = ({ e }: { e: EngineSummary }) =>
  e.installing ? <Chip kind="in2">Installing</Chip>
    : !e.installed && (e.state === 'not_set_up' || e.state === 'stopped') ? <Chip>Not installed</Chip>
      : <Chip kind={STATES[e.state][1]}>{STATES[e.state][0]}</Chip>

export const part = (j: Job) => (j.total ? Math.min(1, j.done / j.total) : null)
export const left = (j: Job) => (j.state === 'running' && j.rate > 0 && j.total > j.done ? duration((j.total - j.done) / j.rate) + ' left' : '')
