// Opens an attached PDF, video or text file in the browser. See attach.ts for what comes out.
import pdfWorker from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url'
import { version as pdfVersion } from 'pdfjs-dist/package.json'
import { clock, frameTimes, FRAME_TOKENS, PAGE_TOKENS, textTokens, type Attached, type Part } from './attach'

/** The model would need to read pictures for this file. */
export class NeedsPictures extends Error {}

export interface Room { tokens: number; sees: boolean }

const MOST_PAGES = 300
const MOST_SCANS = 20
const PAGE_SIDE = 1536
const FRAME_SIDE = 768
const MOST_BYTES = 200 << 20

export async function read(file: File, kind: Attached['kind'], at: Room): Promise<Attached> {
  if (kind === 'video') return video(file, at)
  if (file.size > MOST_BYTES) throw new Error(file.name + ' is too large to read here.')
  return kind === 'pdf' ? pdf(file, at) : text(file, at)
}

async function text(file: File, at: Room): Promise<Attached> {
  const words = await file.text()
  if (words.includes('\u0000')) throw new Error(file.name + ' isn’t a text file.')
  if (!words.trim()) throw new Error(file.name + ' is empty.')
  if (textTokens(words) > at.tokens) throw new Error(file.name + ' is longer than what this chat can still hold.')
  return { name: file.name, kind: 'text', about: 'Text file', parts: [{ text: `The file "${file.name}":\n\n${words}` }] }
}

function canvas(width: number, height: number) {
  const c = document.createElement('canvas')
  c.width = Math.max(1, Math.round(width)); c.height = Math.max(1, Math.round(height))
  return c
}

async function pdf(file: File, at: Room): Promise<Attached> {
  const pdfjs = await import('pdfjs-dist/legacy/build/pdf.mjs')
  pdfjs.GlobalWorkerOptions.workerSrc = pdfWorker
  const from = `/assets/pdfjs-${pdfVersion}/`
  // No WebAssembly: the page's policy doesn't allow it. pdf.js has plain JavaScript for the same.
  const task = pdfjs.getDocument({ data: await file.arrayBuffer(), useWasm: false, wasmUrl: from, cMapUrl: from + 'cmaps/', cMapPacked: true, standardFontDataUrl: from + 'standard_fonts/' })
  try {
    const doc = await task.promise.catch((e: Error) => {
      throw new Error(e.name === 'PasswordException' ? file.name + ' is locked with a password. Save a copy without one and attach that.' : 'halOS can’t open ' + file.name + '. It may be damaged.')
    })
    const parts: Part[] = []
    let tokens = 0, pages = 0, pictures = 0, blind = 0, full = false
    for (let n = 1; n <= Math.min(doc.numPages, MOST_PAGES); n++) {
      const page = await doc.getPage(n)
      const words = (await page.getTextContent()).items.map((i) => 'str' in i ? i.str + (i.hasEOL ? '\n' : '') : '').join('').trim()
      // A page with next to no text is a scan, or a drawing.
      const scan = words.replace(/\s/g, '').length < 20
      if (scan && !at.sees) { blind++; continue }
      const cost = scan ? PAGE_TOKENS : textTokens(words)
      if (tokens + cost > at.tokens || (scan && pictures >= MOST_SCANS)) { full = true; break }
      tokens += cost
      pages = n
      if (!scan) { parts.push({ text: `Page ${n} of "${file.name}":\n\n${words}` }); continue }
      const size = page.getViewport({ scale: 1 })
      const viewport = page.getViewport({ scale: Math.min(3, PAGE_SIDE / Math.max(size.width, size.height)) })
      const c = canvas(viewport.width, viewport.height)
      await page.render({ canvas: c, viewport }).promise
      parts.push({ text: `Page ${n} of "${file.name}", as a picture:` }, { image: c.toDataURL('image/jpeg', 0.85) })
      pictures++
    }
    if (!parts.length) {
      if (blind) throw new NeedsPictures(file.name + ' is a scan, so it has to be read as pictures.')
      throw new Error(file.name + ' is longer than what this chat can still hold.')
    }
    const cut = full || doc.numPages > MOST_PAGES
    let about = cut ? `Pages 1–${pages} of ${doc.numPages}: the rest doesn’t fit` : doc.numPages === 1 ? '1 page' : doc.numPages + ' pages'
    if (pictures) about += `, ${pictures === doc.numPages ? 'read' : pictures + ' of them'} as ${pictures === 1 ? 'a picture' : 'pictures'}`
    if (blind) about += `. ${blind} scanned ${blind === 1 ? 'page is' : 'pages are'} left out`
    if (cut || blind) parts.push({ text: `(Only part of "${file.name}" is here: ${about}.)` })
    return { name: file.name, kind: 'pdf', about, parts }
  } finally { await task.destroy() }
}

/** Waits for one event of a video, and gives up on a file the browser can't play. */
function once(v: HTMLVideoElement, event: string) {
  return new Promise<void>((done, failed) => {
    const end = (ok: boolean) => { clearTimeout(late); v.removeEventListener(event, yes); v.removeEventListener('error', no); ok ? done() : failed(new Error()) }
    const yes = () => end(true), no = () => end(false)
    const late = setTimeout(no, 20000)
    v.addEventListener(event, yes)
    v.addEventListener('error', no)
  })
}

async function video(file: File, at: Room): Promise<Attached> {
  if (!at.sees) throw new NeedsPictures('A video is read as still pictures.')
  const v = document.createElement('video')
  const url = URL.createObjectURL(file)
  try {
    v.muted = true; v.playsInline = true; v.preload = 'auto'
    const loaded = once(v, 'loadeddata')
    v.src = url
    v.load()
    await loaded
    // A recording made in a browser doesn't say how long it is until its end was looked for.
    if (v.duration === Infinity) { const known = once(v, 'seeked'); v.currentTime = 1e9; await known }
    const length = v.duration
    if (!v.videoWidth || !Number.isFinite(length) || length <= 0) throw new Error()
    const times = frameTimes(length, Math.floor(at.tokens / FRAME_TOKENS))
    if (times.length < Math.min(4, frameTimes(length).length)) throw new NoRoom()
    const by = Math.min(1, FRAME_SIDE / Math.max(v.videoWidth, v.videoHeight))
    const c = canvas(v.videoWidth * by, v.videoHeight * by)
    const g = c.getContext('2d')!
    const parts: Part[] = [{ text: `The video "${file.name}" is ${clock(length)} long. These are ${times.length} still pictures from it, in order. There is no sound.` }]
    for (const t of times) {
      const there = once(v, 'seeked')
      v.currentTime = t
      await there
      g.drawImage(v, 0, 0, c.width, c.height)
      parts.push({ text: `At ${clock(t)}:` }, { image: c.toDataURL('image/jpeg', 0.82) })
    }
    return { name: file.name, kind: 'video', about: `${clock(length)} long, seen as ${times.length} still pictures, without sound`, parts }
  } catch (e) {
    if (e instanceof NoRoom) throw new Error(file.name + ' doesn’t fit in what this chat can still hold. Start a new chat.')
    throw new Error('This browser can’t play ' + file.name + '. Try an MP4 (H.264) or WebM video.')
  } finally {
    v.removeAttribute('src'); v.load()
    URL.revokeObjectURL(url)
  }
}
class NoRoom extends Error {}
