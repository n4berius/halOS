// What the whole page shares: the session, the overview that is polled, messages and dialogs.
import { useEffect, useLayoutEffect, useReducer, useRef, useState } from 'preact/hooks'
import { parts } from './path'
import { api, ApiError, get, post, type EngineSummary, type Job, type Money, type Overview, type Session } from './api'

export interface Ask {
  title: string
  text: string
  ok: string
  danger?: boolean
  removed?: string // the repository of a model without refusals: warn, and have it accepted first
  elsewhere?: boolean // `run` records that acceptance itself, on another machine
  run: () => Promise<unknown>
}
interface Toast { id: number; text: string; error: boolean }
interface State {
  session: Session | null
  overview: Overview | null
  lost: boolean // the server does not answer
  ask: Ask | null
  toasts: Toast[]
  power: 'restart' | 'shutdown' | null
  tour: string | null // the step of the tour that is shown
  money: Money | null // which currency to show, and the rates
}
export const state: State = { session: null, overview: null, lost: false, ask: null, toasts: [], power: null, tour: null, money: null }

const subs = new Set<() => void>()
export function set(patch: Partial<State>) {
  Object.assign(state, patch)
  subs.forEach((f) => f())
}
export function useStore(): State {
  const [, redraw] = useReducer((n: number) => n + 1, 0)
  useLayoutEffect(() => {
    const f = () => redraw(undefined as never)
    subs.add(f)
    return () => { subs.delete(f) }
  }, [])
  return state
}

let toastId = 0
export function say(text: string, error = false) {
  const id = ++toastId
  set({ toasts: [...state.toasts.filter((t) => t.text !== text), { id, text, error }].slice(-3) })
  if (!error) setTimeout(() => dismiss(id), 4000)
}
export const dismiss = (id: number) => set({ toasts: state.toasts.filter((t) => t.id !== id) })
export const ask = (a: Ask) => set({ ask: a })

// Turns any error into a sentence. A 401 leads back to sign-in.
export function explain(e: unknown): string {
  if (e instanceof ApiError) {
    if (e.status === 401 && state.session?.state === 'ready') signedOut()
    return e.message
  }
  return e instanceof Error ? e.message : String(e)
}
/** What has to end with a person's session. The chat adds itself here. */
export const leaving = new Set<() => void>()
/** What ends only with the Sign out button: written things wait for someone whose session ran out. */
export const signingOut = new Set<() => void>()
export function signedOut() {
  if (!state.session) return
  leaving.forEach((f) => f())
  // Someone chose a password meanwhile, or halOS started again: ask it anew.
  if (state.session.open) return location.reload()
  set({ session: { ...state.session, state: 'signed_out', user: undefined }, overview: null, ask: null, money: null, toasts: [] })
}
/** The Sign out button. What was being written goes too: it waits only for someone whose session ran out. */
export async function signOut() {
  await post('/logout')
  signingOut.forEach((f) => f())
  signedOut()
  try { sessionStorage.removeItem('unsent') } catch { /* private window */ }
}
/** The version this page came with. After an update the page loads again, so that it fits the service. */
let version = ''
function outdated(v: string): boolean {
  version ||= v
  if (v === version) return false
  // Not under someone's hands. A message being written in Chat is kept (see chat.tsx).
  const at = document.activeElement
  if (document.querySelector('dialog[open]') || (at?.matches('input, textarea, select') && !at.closest('.chat'))) return false
  location.reload()
  return true
}
export function setSession(session: Session) {
  if (outdated(session.version)) return
  set({ session })
  if (session.state === 'ready') { refresh(); loadMoney() }
}
/** Without it, money shows in dollars. */
export const loadMoney = () => get<Money>('/money').then((money) => set({ money }), () => {})

let timer: ReturnType<typeof setTimeout> | undefined
let polling = false
/** How often in a row halOS didn’t answer. */
let missed = 0
export async function refresh() {
  if (polling || state.session?.state !== 'ready' || state.power) return
  polling = true
  clearTimeout(timer)
  // An answer that comes after signing out, or in again as another, is the last person's: it is dropped.
  const asker = state.session.user?.name
  try {
    // Given up after a while: a dead connection would else end the asking for good.
    const o = await api<Overview>('GET', '/overview', undefined, AbortSignal.timeout(10000))
    if (state.session?.user?.name !== asker) return
    if (outdated(o.version)) return
    if (state.session?.state === 'ready') {
      // Someone else signed in at this browser, in another tab: what is on this page is the last person's.
      if (state.session.user && o.me !== state.session.user.name) { leaving.forEach((f) => f()); return location.reload() }
      const before = state.overview?.jobs ?? []
      missed = 0
      set({ overview: o, lost: false })
      if (o.restarting) return set({ power: 'restart' })
      for (const j of o.jobs) {
        const was = before.find((b) => b.id === j.id)
        if (was?.state !== 'running') continue
        if (j.state === 'done') say(j.title + ' has finished')
        if (j.state === 'failed') say(j.title + ' did not finish. ' + j.message, true)
      }
    }
  } catch (e) {
    if (state.session?.user?.name !== asker) return
    if (e instanceof ApiError && e.status === 401) signedOut()
    // Once is nothing: a page that was out of sight often finds its connection closed.
    else if (++missed > 1) set({ lost: true })
  } finally {
    polling = false
    clearTimeout(timer)
    if (!document.hidden) timer = setTimeout(refresh, missed === 1 ? 500 : 2000)
  }
}
document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh() })

// The one that is starting, or else the one set to run. Only one runs at a time. With neither, one that is installed.
export const theEngine = (o = state.overview): EngineSummary | null =>
  o?.engines.find((e) => e.state === 'starting' || e.state === 'installing') ?? o?.engines.find((e) => e.active)
    ?? o?.engines.find((e) => e.installed && e.model) ?? o?.engines.find((e) => e.installed) ?? o?.engines[0] ?? null
export const activeJobs = (o = state.overview): Job[] => (o?.jobs ?? []).filter((j) => j.state === 'running' || j.state === 'paused')
export const isAdmin = () => state.session?.user?.role === 'admin'

// Loads a GET route. Keeps the last answer while it loads again. `watch` reloads it when it changes.
export function useGet<T>(path: string | null, watch: unknown = '', everyMs = 0) {
  const [data, setData] = useState<T | null>(null)
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(false)
  const [tick, reload] = useReducer((n: number) => n + 1, 0)
  const last = useRef('')
  useEffect(() => {
    if (!path) return
    let live = true
    let t: ReturnType<typeof setTimeout>
    const same = last.current.split('?')[0] === path.split('?')[0]
    last.current = path
    if (!same) setData(null)
    const load = async () => {
      if (!document.hidden) {
        setLoading(true)
        try {
          const d = await get<T>(path)
          if (live) { setData(d); setError('') }
        } catch (e) {
          if (live) setError(explain(e))
        }
        if (live) setLoading(false)
      }
      if (live && everyMs) t = setTimeout(load, everyMs)
    }
    load()
    return () => { live = false; clearTimeout(t) }
  }, [path, watch, tick, everyMs])
  return { data, error, loading, reload: () => reload(undefined as never) }
}

// ---- Address in the bar: #/models/downloads -> ['models', 'downloads'] ----
// Pages that moved: links and bookmarks from before still open them.
const MOVED: Record<string, string[]> = { sounds: ['chat', 'sounds'] }
export const route = () => {
  const [first, ...rest] = parts(location.hash)
  if (first === 'reporting' && rest[0] === 'speed') return ['benchmarks', 'speed']
  return first === undefined ? [] : [...(Object.hasOwn(MOVED, first) ? MOVED[first] : [first]), ...rest]
}
export const go = (path: string) => { location.hash = '#' + path }
export function useRoute() {
  const [r, setR] = useState(route)
  useEffect(() => {
    const f = () => setR((old) => { const now = route(); return now.join('/') === old.join('/') ? old : now })
    addEventListener('hashchange', f)
    // The address may have changed between the first drawing and this line, with nobody listening.
    f()
    return () => removeEventListener('hashchange', f)
  }, [])
  return r
}
