// What a page that makes things needs to know about what halOS kept of them. See pages/artifacts.tsx.
import { del, insist, type Artifacts } from './api'
import { say } from './store'

/** A name for one request, so that its page finds what halOS kept of it. */
export const newRef = () => Array.from(crypto.getRandomValues(new Uint8Array(12)), (n) => n.toString(16).padStart(2, '0')).join('')

/** The ids of what was kept of a request, in the order it was made, and why something wasn't. */
export async function keptOf(ref: string, expected: number) {
  const kept = await insist<Artifacts>('GET', '/artifacts').catch(() => null)
  if (!kept) return { ids: [] as string[], why: 'halOS can’t tell whether this was kept in Artifacts. Save it to be sure.' }
  const ids = kept.items.filter((a) => a.ref === ref).map((a) => a.id).reverse()
  return { ids, why: ids.length < expected ? (kept.full ?? 'halOS couldn’t keep this in Artifacts.') + ' Save it before you leave this page.' : '' }
}

export async function deleteKept(id: string) {
  await del('/artifacts/' + id)
  say('Deleted')
}
