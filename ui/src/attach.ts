// What a file becomes in a chat message: text and still pictures, which every engine takes.
// PDFs and videos are opened in the browser (read.ts). Nothing here needs a browser, so `npm test` can run it.

export type Part = { text: string } | { image: string }
export interface Attached { name: string; kind: 'pdf' | 'video' | 'text'; about: string; parts: Part[] }

/** Tokens a part takes, roughly and on the high side: models count pictures differently. */
export const PAGE_TOKENS = 1800
export const FRAME_TOKENS = 500
export const textTokens = (text: string) => Math.ceil(text.length / 3.5)

/** Kept free for the question and the reply. */
const SPARE = 4096
/** How many tokens a file may take: what the context has left. Without a known context, a generous fixed amount. */
export const room = (context: number | null, used: number) => Math.max(0, context ? context - used - Math.min(SPARE, context / 4) : 150_000)

export const clock = (s: number) => {
  const t = Math.floor(s), h = Math.floor(t / 3600), m = Math.floor(t / 60) % 60
  return (h ? h + ':' + String(m).padStart(2, '0') : String(m)) + ':' + String(t % 60).padStart(2, '0')
}

/** The moments of a video to take a picture of: one a second, at least 4 and at most 24, spread evenly. */
export function frameTimes(seconds: number, fit = 24): number[] {
  const n = Math.min(Math.max(4, Math.ceil(seconds)), 24, fit)
  return Array.from({ length: Math.max(0, n) }, (_, i) => (seconds * (i + 0.5)) / n)
}

export function kindOf(f: { name: string; type: string }): 'picture' | Attached['kind'] | null {
  const name = f.name.toLowerCase()
  if (f.type.startsWith('image/')) return 'picture'
  if (f.type.startsWith('video/') || /\.(mp4|m4v|mov|webm|mkv)$/.test(name)) return 'video'
  if (f.type === 'application/pdf' || name.endsWith('.pdf')) return 'pdf'
  if (f.type.startsWith('text/') || /\.(txt|md|markdown|csv|tsv|json|log|xml|yaml|yml|toml)$/.test(name)) return 'text'
  return null
}

type Sent = { type: 'text'; text: string } | { type: 'image_url'; image_url: { url: string } }

/** The content of a message as the API takes it. `sees`: the model reads pictures. */
export function content(m: { text: string; images?: string[]; files?: Attached[] }, sees: boolean): string | Sent[] {
  const all: Part[] = [...(m.files ?? []).flatMap((f) => f.parts), ...(m.images ?? []).map((image) => ({ image }))]
  if (!all.length) return m.text
  const sent: Sent[] = []
  let left = false
  for (const p of all) {
    if ('text' in p) sent.push({ type: 'text', text: p.text })
    else if (sees) sent.push({ type: 'image_url', image_url: { url: p.image } })
    else left = true
  }
  if (left) sent.push({ type: 'text', text: '(Pictures that were here are left out: this model can’t read them.)' })
  if (m.text) sent.push({ type: 'text', text: m.text })
  // Plain text where there is no picture: every model takes that.
  return sent.every((s) => s.type === 'text') ? sent.map((s) => (s as { text: string }).text).join('\n\n') : sent
}
