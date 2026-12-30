// What a page asks a model for goes on in halOS when the connection is gone: a phone drops it for a tab
// that isn't in front, and a page can be loaded again. The page gives each request a name and asks
// for the answer again by it. Only Stop ends the work. See crates/halosd/src/api/making.rs.
import { get, insist, ApiError } from './api'
import { newRef } from './kept'
import { signedOut } from './store'

export { newRef }

export interface Waiting { id: string; page: string; about: string; seconds: number; done: boolean }

/** The headers that name a request, so that halOS goes on with it without the page. */
export const named = (page: string, ref: string, about = '') => ({
  'x-halos-patient': '1', 'x-halos-page': page, 'x-halos-ref': ref, 'x-halos-about': encodeURIComponent([...about].slice(0, 300).join('')),
})

/** What halOS is still making for this page, or has made and not shown yet. */
export async function waiting(page: string) {
  const all = await get<Waiting[]>('/making').catch(() => [] as Waiting[])
  return all.filter((w) => w.page === page).map((w) => ({ ...w, about: decodeURIComponent(w.about) }))
}

/** Stops the work, or lets halOS forget an answer that the page has. */
export const drop = (ref: string) => { insist('DELETE', '/making/' + ref).catch(() => {}) }

const LOST = 'The connection to halOS was lost, and it no longer has this.'
const AWAY = 5000 // ms out of sight, after which a connection is asked for anew
const SILENT = 10000 // ms a kept answer may take to begin, before it is asked for on another connection

/** Waits, or less when the page is looked at again or the network is back. */
const pause = (ms: number) => new Promise<void>((done) => {
  const go = () => { clearTimeout(t); removeEventListener('online', go); document.removeEventListener('visibilitychange', go); done() }
  const t = setTimeout(go, ms)
  addEventListener('online', go); document.addEventListener('visibilitychange', go)
})

/** Whether halOS has it. Asks until halOS answers, however long the page is cut off. */
async function has(ref: string, stop: AbortSignal) {
  for (;;) {
    stop.throwIfAborted()
    try {
      return (await insist<Waiting[]>('GET', '/making')).some((w) => w.id === ref)
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) { signedOut(); throw e }
      await pause(2000)
    }
  }
}

/**
 * The answer to a request named `ref`. `ask` sends it, or nothing when it was sent before the page
 * was loaded. `read` takes the answer in, and starts again from the beginning after a lost connection.
 */
export async function follow<T>(ref: string, ask: ((signal: AbortSignal) => Promise<Response>) | null, stop: AbortSignal,
  read: (r: Response, again: boolean) => Promise<T>): Promise<T> {
  const replay = (signal: AbortSignal) => fetch('/api/making/' + ref, { signal })
  let open = ask ?? replay
  let again = !ask
  for (;;) {
    const attempt = new AbortController()
    const end = () => attempt.abort()
    stop.addEventListener('abort', end)
    // A connection that was out of sight may be dead without saying so.
    let hidden = 0
    let back = false
    const seen = async () => {
      if (document.hidden) { hidden = Date.now(); return }
      if (!hidden || Date.now() - hidden < AWAY) return
      // Asked until halOS answers, or this connection turns out to be alive after all.
      if (await has(ref, attempt.signal).catch(() => false)) { back = true; end() }
    }
    document.addEventListener('visibilitychange', seen)
    let silent: ReturnType<typeof setTimeout> | undefined
    try {
      stop.throwIfAborted()
      // A kept answer begins at once, unless this connection is dead too.
      if (open === replay) silent = setTimeout(() => { back = true; end() }, SILENT)
      const r = await open(attempt.signal)
      clearTimeout(silent)
      // Nothing is there to show: halOS restarted, or it waited too long.
      if (open === replay && r.status === 404) throw new Gone()
      const out = await read(r, again)
      drop(ref)
      return out
    } catch (e) {
      if (stop.aborted) throw e
      if (e instanceof Gone) throw new Error(LOST)
      // Only a broken connection is asked for again. Everything else is the answer.
      // The connection is closed and the work ended: nobody reads the rest.
      if (!(e instanceof TypeError) && !back) { drop(ref); end(); throw e }
      if (!await has(ref, stop)) throw new Error(LOST)
      open = replay
      again = true
    } finally {
      clearTimeout(silent)
      stop.removeEventListener('abort', end)
      document.removeEventListener('visibilitychange', seen)
    }
  }
}
class Gone extends Error {}

/** `follow` for an answer that comes in one piece: all of it, as a response. */
export const whole = (ref: string, ask: ((signal: AbortSignal) => Promise<Response>) | null, stop: AbortSignal) =>
  follow(ref, ask, stop, async (r) => new Response(await r.blob(), { status: r.status }))
