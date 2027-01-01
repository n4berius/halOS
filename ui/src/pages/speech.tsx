// Speech: read text aloud, and write down what a recording says. audio.cpp does both beside the model
// that chats, so chat goes on meanwhile.
import { useEffect, useReducer, useRef } from 'preact/hooks'
import { Gone } from '../engine'
import { keptOf } from '../kept'
import { drop, named, newRef, waiting, whole } from '../making'
import { bodyOf, current, Fields, headersFor, makersFor, nothingPicked, Picker } from '../pick'
import type { Maker } from '../api'
import { isAdmin, signingOut, say, signedOut, useStore } from '../store'
import { Wait } from '../ui'
import { asWav, canRecord, useVoices, YourVoices } from './voices'
import { Choose } from './sounds'

interface Clip { id: number; title: string; url: string; file: string }
interface Words { id: number; title: string; text: string; file: string }
// Kept outside the page, so that work goes on while you look at another one.
const made = {
  owner: '', count: 0,
  text: '', own: '' /* the copied voice to speak in, or none */, voicing: nothingPicked(), writer: nothingPicked(),
  speaking: null as null | AbortController, speakRef: '', speakError: '', clips: [] as Clip[],
  file: null as File | null, writing: null as null | AbortController, writeRef: '', writeError: '', words: [] as Words[],
  recorder: null as null | MediaRecorder, unkept: '',
  redraw: () => {},
}
function forget() {
  made.speaking?.abort()
  made.writing?.abort()
  stopRecording(false)
  made.clips.forEach((c) => URL.revokeObjectURL(c.url))
  Object.assign(made, { clips: [], words: [], text: '', own: '', voicing: nothingPicked(), writer: nothingPicked(), file: null, speaking: null, writing: null, speakError: '', writeError: '', unkept: '' })
}
signingOut.add(forget)

const slug = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40)

const reason = (answer: any, status: number) => (typeof answer?.error === 'string' ? answer.error : answer?.error?.message) || 'Nothing came back (' + status + ').'
type Ask = ((signal: AbortSignal) => Promise<Response>) | null

const send = (m: Maker, page: string, path: string, ref: string, about: string, body: BodyInit, type?: string) => async (signal: AbortSignal) => {
  const r = await fetch(path, { method: 'POST', signal, body, headers: { 'x-halos': '1', ...named(page, ref, about), ...headersFor(m), ...(type && { 'content-type': type }) } })
  if (r.status === 401) signedOut()
  return r
}

async function speak(m: Maker) {
  const input = made.text.trim()
  if (!input || made.speaking) return
  const ref = newRef()
  const body = bodyOf(made.voicing, m, input)
  if (m.clones && made.own) body.voice = made.own
  await spoken(ref, input, send(m, 'speak', '/v1/audio/speech', ref, input, JSON.stringify(body), 'application/json'))
}

/** Waits for the speech of a request and shows it. `ask` is null when the page didn't send it. */
async function spoken(ref: string, input: string, ask: Ask) {
  const abort = (made.speaking = new AbortController())
  made.speakRef = ref
  made.speakError = ''
  made.unkept = ''
  made.redraw()
  try {
    const r = await whole(ref, ask, abort.signal)
    const answer = await r.blob()
    // A reason is JSON; a sound begins otherwise.
    if (!r.ok || (await answer.slice(0, 1).text()) === '{') {
      throw new Error(reason(await answer.text().then(JSON.parse).catch(() => null), r.status))
    }
    const { why } = await keptOf(ref, 1)
    if (made.speaking !== abort) return
    made.unkept = why
    const wav = (await answer.slice(0, 4).text()) === 'RIFF'
    made.clips = [{ id: ++made.count, title: input, url: URL.createObjectURL(answer.slice(0, answer.size, wav ? 'audio/wav' : 'audio/mpeg')), file: (slug(input) || 'speech') + (wav ? '.wav' : '.mp3') }, ...made.clips]
  } catch (x) {
    if (made.speaking !== abort) return
    if (!abort.signal.aborted) made.speakError = (x as Error).message
  }
  made.speaking = null
  made.redraw()
}

async function write(m: Maker) {
  const file = made.file
  if (!file || made.writing) return
  const ref = newRef()
  await written(ref, file.name, async (signal) => {
    const form = new FormData()
    form.append('model', m.id)
    form.append('file', m.wav ? await smallWav(file) : file)
    return send(m, 'transcribe', '/v1/audio/transcriptions', ref, file.name, form)(signal)
  })
}

/** For a model that reads only WAV, and not a large one. */
async function smallWav(file: File) {
  const wav = await asWav(file)
  if (wav.size > 25 << 20) throw new Error('That recording is too long for this engine, which takes about 13 minutes. Choose another engine.')
  return wav
}

/** Waits for the words of a recording and shows them. */
async function written(ref: string, name: string, ask: Ask) {
  const abort = (made.writing = new AbortController())
  made.writeRef = ref
  made.writeError = ''
  made.unkept = ''
  made.redraw()
  try {
    const r = await whole(ref, ask, abort.signal)
    const answer = await r.json().catch(() => null)
    if (typeof answer?.text !== 'string') throw new Error(reason(answer, r.status))
    // Nothing heard, nothing kept.
    const { why } = answer.text ? await keptOf(ref, 1) : { why: '' }
    if (made.writing !== abort) return
    made.unkept = why
    const title = name.replace(/\.[^.]*$/, '') || 'recording'
    made.words = [{ id: ++made.count, title: name, text: answer.text, file: (slug(title) || 'recording') + '.txt' }, ...made.words]
  } catch (x) {
    if (made.writing !== abort) return
    if (!abort.signal.aborted) made.writeError = (x as Error).message
  }
  made.writing = null
  made.redraw()
}

/** Takes up what halOS went on with while the page was away. */
async function resume() {
  const speaks = async () => { for (const w of await waiting('speak')) { if (made.speaking) return; await spoken(w.id, w.about, null) } }
  const writes = async () => { for (const w of await waiting('transcribe')) { if (made.writing) return; await written(w.id, w.about, null) } }
  await Promise.all([speaks(), writes()])
}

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

/** With a copied voice, the model is told only how to speak. */
const manner = (m: Maker, words: boolean): Maker => ({ ...m, fields: m.fields?.map((f) => f.key !== 'instructions' ? f
  : { ...f, label: 'Manner (optional)', placeholder: words ? 'Leave empty for the closest copy' : 'Slow and cheerful' }) })

export function Speech() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's words.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { made.redraw = () => tick(undefined as never); resume(); return () => { made.redraw = () => {} } }, [])
  // The microphone is let go when the page is left.
  useEffect(() => () => stopRecording(true), [])
  const picker = useRef<HTMLInputElement>(null)
  if (!overview) return <Wait />
  const voices = makersFor(overview.makers, 'speak')
  const writers = makersFor(overview.makers, 'transcribe')
  const voice = current(voices, made.voicing)
  const writer = current(writers, made.writer)
  const { voices: mine, load } = useVoices(!!voice?.clones)
  const own = voice?.clones ? mine?.voices.find((v) => v.id === made.own) : undefined
  // One that was removed isn't asked for.
  if (mine && made.own && !mine.voices.some((v) => v.id === made.own)) made.own = ''
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  return (
    <>
      {!voice && !writer && <p class="mut lead">Have text read aloud, or a recording written down, by a model on this machine. It runs beside your chat model.</p>}
      {(voice?.engine === 'audio' || writer?.engine === 'audio') && <Gone id="audio" />}
      {voice && <section class="pn c">
        <div class="r"><h2 class="grow">Read text aloud</h2></div>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); speak(voice) }}>
          <Picker all={voices} now={voice} set={(engine, model) => set('voicing', { ...made.voicing, engine, model })} />
          <label class="f">Text<textarea class="in" rows={5} maxLength={voice.longest} required value={made.text} onInput={(ev) => set('text', ev.currentTarget.value)} /></label>
          {voice.clones && mine && mine.voices.length > 0 && <label class="f">Voice<select class="in" value={made.own} onChange={(ev) => set('own', ev.currentTarget.value)}>
            <option value="">A voice you describe</option>
            {mine.voices.map((v) => <option key={v.id} value={v.id}>{v.name}</option>)}
          </select></label>}
          <Fields wide={false} p={made.voicing} m={voice} set={(values) => set('voicing', { ...made.voicing, values })} />
          <Fields wide p={made.voicing} m={own ? manner(voice, own.words) : voice} set={(values) => set('voicing', { ...made.voicing, values })} />
          <div class="r">
            <button class="b p" disabled={!made.text.trim() || !!made.speaking}>{made.speaking ? 'Making speech…' : 'Read aloud'}</button>
            {made.speaking && <button type="button" class="b" onClick={() => { drop(made.speakRef); made.speaking?.abort(); set('speaking', null) }}>Stop</button>}
          </div>
          {made.speakError && <p class="err" role="alert">{made.speakError}</p>}
        </form>
      </section>}
      {voice?.clones && mine && <YourVoices voices={mine} load={load} />}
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
        <div class="r"><h2 class="grow">Write down a recording</h2></div>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); write(writer) }}>
          <Picker all={writers} now={writer} set={(engine, model) => set('writer', { ...made.writer, engine, model })} />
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
            {made.writing && <button type="button" class="b" onClick={() => { drop(made.writeRef); made.writing?.abort(); set('writing', null) }}>Stop</button>}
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
