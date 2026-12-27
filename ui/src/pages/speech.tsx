// Speech: read text aloud, and write down what a recording says. audio.cpp does both beside the model
// that chats, so chat goes on meanwhile.
import { useEffect, useReducer, useRef } from 'preact/hooks'
import { Gone } from '../engine'
import { keptOf, newRef } from '../kept'
import { isAdmin, signingOut, say, signedOut, useStore } from '../store'
import { Wait } from '../ui'
import { Choose } from './sounds'

/** Supertonic's voices. */
const VOICES: [string, string][] = [
  ...[1, 2, 3, 4, 5].map((n): [string, string] => ['F' + n, 'Woman ' + n]),
  ...[1, 2, 3, 4, 5].map((n): [string, string] => ['M' + n, 'Man ' + n]),
]
const SPOKEN = 'en ar bg cs da de el es et fi fr hi hr hu id it ja ko lt lv nl pl pt ro ru sk sl sv tr uk vi'.split(' ')
const names = new Intl.DisplayNames(['en'], { type: 'language' })

interface Clip { id: number; title: string; url: string; file: string }
interface Words { id: number; title: string; text: string; file: string }
const own = (navigator.language || 'en').slice(0, 2)
// Kept outside the page, so that work goes on while you look at another one.
const made = {
  owner: '', count: 0,
  text: '', voice: 'F1', language: SPOKEN.includes(own) ? own : 'en', speed: 1,
  speaking: null as null | AbortController, speakError: '', clips: [] as Clip[],
  model: '', file: null as File | null, writing: null as null | AbortController, writeError: '', words: [] as Words[],
  recorder: null as null | MediaRecorder, unkept: '',
  redraw: () => {},
}
function forget() {
  made.speaking?.abort()
  made.writing?.abort()
  stopRecording(false)
  made.clips.forEach((c) => URL.revokeObjectURL(c.url))
  Object.assign(made, { clips: [], words: [], text: '', file: null, speaking: null, writing: null, speakError: '', writeError: '', unkept: '' })
}
signingOut.add(forget)

const slug = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40)

/** x-halos-patient: the answer begins at once, however long the work takes. */
async function send(path: string, abort: AbortController, ref: string, body: BodyInit, type?: string) {
  const r = await fetch(path, { method: 'POST', signal: abort.signal, body, headers: { 'x-halos': '1', 'x-halos-patient': '1', 'x-halos-ref': ref, ...(type && { 'content-type': type }) } })
  if (r.status === 401) signedOut()
  return r
}
const reason = (answer: any, status: number) => (typeof answer?.error === 'string' ? answer.error : answer?.error?.message) || 'Nothing came back (' + status + ').'
const failed = (x: unknown) => x instanceof TypeError ? 'The connection to halOS was lost.' : (x as Error).message

async function speak(model: string) {
  const input = made.text.trim()
  if (!input || made.speaking) return
  const abort = (made.speaking = new AbortController())
  made.speakError = ''
  made.unkept = ''
  made.redraw()
  try {
    const ref = newRef()
    const r = await send('/v1/audio/speech', abort, ref, JSON.stringify({ model, input, voice: made.voice, language: made.language, speed: made.speed }), 'application/json')
    const answer = await r.blob()
    // A reason is JSON; an MP3 begins otherwise.
    if (!r.ok || (await answer.slice(0, 1).text()) === '{') {
      throw new Error(reason(await answer.text().then(JSON.parse).catch(() => null), r.status))
    }
    const { why } = await keptOf(ref, 1)
    if (made.speaking !== abort) return
    made.unkept = why
    made.clips = [{ id: ++made.count, title: input, url: URL.createObjectURL(answer.slice(0, answer.size, 'audio/mpeg')), file: (slug(input) || 'speech') + '.mp3' }, ...made.clips]
  } catch (x) {
    if (made.speaking !== abort) return
    if (!abort.signal.aborted) made.speakError = failed(x)
  }
  made.speaking = null
  made.redraw()
}

async function write(model: string) {
  const file = made.file
  if (!file || made.writing) return
  const abort = (made.writing = new AbortController())
  made.writeError = ''
  made.unkept = ''
  made.redraw()
  try {
    const form = new FormData()
    form.append('model', model)
    form.append('file', file)
    const ref = newRef()
    const r = await send('/v1/audio/transcriptions', abort, ref, form)
    const answer = await r.json().catch(() => null)
    if (typeof answer?.text !== 'string') throw new Error(reason(answer, r.status))
    // Nothing heard, nothing kept.
    const { why } = answer.text ? await keptOf(ref, 1) : { why: '' }
    if (made.writing !== abort) return
    made.unkept = why
    const title = file.name.replace(/\.[^.]*$/, '') || 'recording'
    made.words = [{ id: ++made.count, title: file.name, text: answer.text, file: (slug(title) || 'recording') + '.txt' }, ...made.words]
  } catch (x) {
    if (made.writing !== abort) return
    if (!abort.signal.aborted) made.writeError = failed(x)
  }
  made.writing = null
  made.redraw()
}

/** A browser gives its microphone only to a page that came over HTTPS. */
const canRecord = () => window.isSecureContext && !!navigator.mediaDevices?.getUserMedia && 'MediaRecorder' in window

async function record() {
  made.writeError = ''
  try {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true })
    const parts: Blob[] = []
    const recorder = new MediaRecorder(stream)
    recorder.ondataavailable = (e) => parts.push(e.data)
    recorder.onstop = () => {
      stream.getTracks().forEach((t) => t.stop())
      if (made.recorder !== recorder) return
      made.recorder = null
      const type = recorder.mimeType
      made.file = new File(parts, 'recording.' + (type.includes('mp4') ? 'm4a' : type.includes('ogg') ? 'ogg' : 'webm'), { type })
      made.redraw()
    }
    made.recorder = recorder
    made.file = null
    recorder.start()
  } catch {
    made.writeError = 'The browser didn’t give halOS the microphone.'
  }
  made.redraw()
}

function stopRecording(keep: boolean) {
  const r = made.recorder
  if (!r) return
  if (!keep) made.recorder = null
  r.stop()
}

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text)
    say('Copied')
  } catch {
    say('The browser didn’t allow copying. Select the text instead.')
  }
}

/** For a file made from text that the page already holds. */
function saveText(w: Words) {
  const url = URL.createObjectURL(new Blob([w.text + '\n'], { type: 'text/plain' }))
  const a = Object.assign(document.createElement('a'), { href: url, download: w.file })
  a.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export function Speech() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's words.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { made.redraw = () => tick(undefined as never); return () => { made.redraw = () => {} } }, [])
  // The microphone is let go when the page is left.
  useEffect(() => () => stopRecording(true), [])
  const picker = useRef<HTMLInputElement>(null)
  if (!overview) return <Wait />
  const voice = overview.audio.find((x) => x.makes === 'Read aloud')
  const writers = overview.audio.filter((x) => x.makes === 'Transcription')
  const writer = writers.find((x) => x.id === made.model) ?? writers[0]
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  return (
    <>
      {!voice && !writer && <p class="mut lead">Have text read aloud, or a recording written down, by a model on this machine. It runs beside your chat model.</p>}
      {(voice || writer) && <Gone id="audio" />}
      {voice && <section class="pn c">
        <div class="r"><h2 class="grow">Read text aloud</h2><span class="mut sm">{voice.name}</span></div>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); speak(voice.id) }}>
          <label class="f">Text<textarea class="in" rows={5} maxLength={20000} required value={made.text} onInput={(ev) => set('text', ev.currentTarget.value)} /></label>
          <div class="r">
            <label class="f grow">Voice<select class="in" value={made.voice} onChange={(ev) => set('voice', ev.currentTarget.value)}>
              {VOICES.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
            </select></label>
            <label class="f grow">Language of the text<select class="in" value={made.language} onChange={(ev) => set('language', ev.currentTarget.value)}>
              {SPOKEN.map((l) => <option key={l} value={l}>{names.of(l)}</option>)}
            </select></label>
            <label class="f grow">Speed<select class="in" value={made.speed} onChange={(ev) => set('speed', Number(ev.currentTarget.value))}>
              {[0.75, 1, 1.25, 1.5].map((s) => <option key={s} value={s}>{s === 1 ? 'Normal' : s + '×'}</option>)}
            </select></label>
          </div>
          <div class="r">
            <button class="b p" disabled={!made.text.trim() || !!made.speaking}>{made.speaking ? 'Making speech…' : 'Read aloud'}</button>
            {made.speaking && <button type="button" class="b" onClick={() => { made.speaking?.abort(); set('speaking', null) }}>Stop</button>}
          </div>
          {made.speakError && <p class="err" role="alert">{made.speakError}</p>}
        </form>
      </section>}
      {made.clips.length > 0 && <section class="pn c">
        <h2>Read aloud</h2>
        <div class="rows">{made.clips.map((c) => (
          <div key={c.id} class="c">
            <b class="clip">{c.title}</b>
            <audio controls preload="metadata" src={c.url} aria-label={c.title} />
            <div class="r">
              <a class="b p" href={c.url} download={c.file}>Save</a>
              <button type="button" class="b d" aria-label={'Remove ' + c.title} onClick={() => { URL.revokeObjectURL(c.url); set('clips', made.clips.filter((x) => x !== c)) }}>Remove</button>
            </div>
          </div>
        ))}</div>
      </section>}
      {writer && <section class="pn c">
        <div class="r"><h2 class="grow">Write down a recording</h2>{writers.length < 2 && <span class="mut sm">{writer.name}</span>}</div>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); write(writer.id) }}>
          {writers.length > 1 && <label class="f">Model<select class="in" value={writer.id} onChange={(ev) => set('model', ev.currentTarget.value)}>
            {writers.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
          </select></label>}
          <input ref={picker} type="file" accept="audio/*,video/*" hidden onChange={(ev) => { const f = ev.currentTarget.files?.[0]; if (f) set('file', f); ev.currentTarget.value = '' }} />
          <div class="r">
            <button type="button" class="b" disabled={!!made.recorder} onClick={() => picker.current?.click()}>Choose a file</button>
            {canRecord() && (made.recorder
              ? <button type="button" class="b d" onClick={() => stopRecording(true)}>Stop recording</button>
              : <button type="button" class="b" onClick={record}>Record</button>)}
          </div>
          <p class="mut sm" role="status">{made.recorder ? 'Recording…' : made.file ? <span class="clip">{made.file.name}</span> : 'Sound or video, at most 200 MB.'}</p>
          {!canRecord() && <p class="mut sm">To record here, open halOS over HTTPS. Choosing a file works without it.</p>}
          <div class="r">
            <button class="b p" disabled={!made.file || !!made.writing}>{made.writing ? 'Writing it down…' : 'Write it down'}</button>
            {made.writing && <button type="button" class="b" onClick={() => { made.writing?.abort(); set('writing', null) }}>Stop</button>}
          </div>
          {made.writeError && <p class="err" role="alert">{made.writeError}</p>}
        </form>
      </section>}
      {made.words.length > 0 && <section class="pn c">
        <h2>Written down</h2>
        <div class="rows">{made.words.map((w) => (
          <div key={w.id} class="c">
            <b class="clip">{w.title}</b>
            <div class="terms box sm" tabIndex={0} role="region" aria-label={'What ' + w.title + ' says'}>{w.text || 'No words were heard.'}</div>
            <div class="r">
              <button type="button" class="b p" onClick={() => copy(w.text)}>Copy</button>
              <button type="button" class="b" onClick={() => saveText(w)}>Save</button>
              <button type="button" class="b d" aria-label={'Remove ' + w.title} onClick={() => set('words', made.words.filter((x) => x !== w))}>Remove</button>
            </div>
          </div>
        ))}</div>
      </section>}
      {made.unkept && <p class="err" role="alert">{made.unkept}</p>}
      {(made.clips.length > 0 || made.words.length > 0) && <p class="mut sm">These are also kept under <a href="#/chat/artifacts">Artifacts</a>.</p>}
      {isAdmin() && <Choose speech />}
    </>
  )
}
