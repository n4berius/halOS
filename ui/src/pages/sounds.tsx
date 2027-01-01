// Music and sound effects: describe one, listen to it, save it. audio.cpp makes them beside the model
// that chats, so chat goes on meanwhile. A package that Halogen is set to run makes them in its place.
import { useEffect, useReducer, useRef, useState } from 'preact/hooks'
import { del, post, type AudioModel, type AudioModels, type AudioProgress, type CatalogModel, type Maker } from '../api'
import { Gone } from '../engine'
import { bytes } from '../format'
import { bodyOf, current, Fields, makersFor, nothingPicked, Picker } from '../pick'
import { deleteKept, keptOf } from '../kept'
import { drop, named, newRef, waiting, whole } from '../making'
import { ask, explain, isAdmin, signingOut, refresh, say, signedOut, useGet, useStore } from '../store'
import { Bar, Btn, Chip, Dialog, Form, Wait } from '../ui'
import { download } from './models'

interface Clip { id: number; title: string; url: string; file: string; kept?: string /* its id in Artifacts */ }
// Kept outside the page, so that a sound goes on being made while you look at another one.
const made = {
  owner: '', clips: [] as Clip[], count: 0, busy: null as null | { since: number; abort: AbortController; ref: string }, error: '',
  prompt: '', job: '', picked: nothingPicked(), unkept: '',
  redraw: () => {},
}
function forget() {
  made.busy?.abort.abort()
  made.clips.forEach((c) => URL.revokeObjectURL(c.url))
  Object.assign(made, { clips: [], busy: null, error: '', prompt: '', picked: nothingPicked(), unkept: '' })
}
signingOut.add(forget)

async function make(m: Maker) {
  const prompt = made.prompt.trim()
  if (!prompt || made.busy) return
  const body = bodyOf(made.picked, m, prompt)
  const ref = newRef()
  await take(ref, prompt, 0, (signal) => fetch('/v1/audio/speech', { method: 'POST', signal, headers: { 'content-type': 'application/json', 'x-halos': '1', ...named('sounds', ref, prompt) }, body: JSON.stringify(body) }))
}

/** Waits for the sound of a request and shows it. `ask` is null when the page didn't send it. */
async function take(ref: string, prompt: string, seconds: number, ask: ((signal: AbortSignal) => Promise<Response>) | null) {
  const abort = new AbortController()
  const mine = (made.busy = { since: Date.now() - seconds * 1000, abort, ref })
  made.error = ''
  made.unkept = ''
  made.redraw()
  try {
    const r = await whole(ref, ask, abort.signal)
    if (r.status === 401) signedOut()
    const answer = await r.blob()
    const start = await answer.slice(0, 4).text()
    if (!r.ok || start !== 'RIFF') {
      const { error } = await answer.text().then(JSON.parse).catch(() => ({}))
      throw new Error((typeof error === 'string' ? error : error?.message) || 'No sound came back (' + r.status + ').')
    }
    const { ids, why } = await keptOf(ref, 1)
    if (made.busy !== mine) return
    made.unkept = why
    const id = ++made.count
    const name = prompt.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'sound'
    made.clips = [{ id, title: prompt, url: URL.createObjectURL(answer.slice(0, answer.size, 'audio/wav')), file: name + '.wav', kept: ids[0] }, ...made.clips]
  } catch (x) {
    if (made.busy !== mine) return
    if (!abort.signal.aborted) made.error = (x as Error).message
  }
  made.busy = null
  made.redraw()
}

/** Takes up what halOS went on making while the page was away. */
async function resume() {
  for (const w of await waiting('sounds')) {
    if (made.busy) return
    await take(w.id, w.about, w.seconds, null)
  }
}

/** The models of the Speech page. The others here are for Music & sounds. */
export const SPEECH: string[] = ['Read aloud', 'Transcription']

/** Where a model of audio.cpp is used, and what the button that goes there says. */
export const audioUse = (makes: string): [string, string] => makes === 'Read aloud' ? ['speech', 'Read text aloud']
  : makes === 'Transcription' ? ['speech', 'Write it down']
  : ['sounds', makes === 'Music' ? 'Make music' : 'Make sounds']

/** ACE Music's licence asks for this wherever its music is offered. */
const Credit = () => <p class="mut sm">Music is made with <a href="https://acemusic.ai" target="_blank" rel="noreferrer">ACE Music</a>.</p>

/** A maker's terms, to read and accept before the download. */
export function Terms({ model, close, then }: { model: Pick<CatalogModel, 'id' | 'name' | 'terms' | 'download'>; close: () => void; then?: () => Promise<void> }) {
  const { data, error, reload } = useGet<{ text: string; url: string; page?: string }>('/models/terms?repo=' + encodeURIComponent(model.terms!))
  const [yes, setYes] = useState(false)
  return (
    <Dialog title={'Terms of ' + model.name} close={close}>
      {!data ? <Wait error={error} retry={reload} /> : <>
        <p class="mut">Its maker allows its use only under these terms. <a href={data.url} target="_blank" rel="noreferrer">{data.page ? 'Read the licence' : 'Read them on Hugging Face'}</a></p>
        {data.page && <p class="mut">Then <a href={data.page} target="_blank" rel="noreferrer">press Agree on its Hugging Face page</a>.</p>}
        <div class="terms box sm" tabIndex={0} role="region" aria-label="The terms">{data.text}</div>
        <Form ok={'Accept and download ' + bytes(model.download)} busy="Starting" disabled={!yes} onCancel={close} run={async () => {
          await post('/models/accept', { repo: 'terms:' + model.terms })
          await (then ? then() : download({ catalog: model.id }))
          close()
        }}>
          <label class="radio"><input type="checkbox" checked={yes} onChange={(e) => setYes(e.currentTarget.checked)} /><span>I have read these terms and accept them.</span></label>
        </Form>
      </>}
    </Dialog>
  )
}

/** For an admin: the models that make sounds, or those for speech, to download or to delete. */
export function Choose({ speech = false }: { speech?: boolean }) {
  const { overview } = useStore()
  const jobs = overview?.jobs.filter((j) => j.kind === 'model').map((j) => j.id + j.state).join()
  const { data, error, reload } = useGet<AudioModels>('/audio', jobs + '|' + overview?.audio.length)
  const [terms, setTerms] = useState<AudioModel | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  const models = data.models.filter((m) => SPEECH.includes(m.makes) === speech)
  const get = async (m: AudioModel) => { await post('/audio/' + m.id + '/download'); await refresh(); reload() }
  return (
    <section class="pn c">
      <h2>{speech ? 'Speech models' : 'Models that make audio'}</h2>
      <div class="rows">{models.map((m) => (
        <div key={m.id} class="c">
          <div class="r">
            <div class="r grow"><b>{m.name}</b><Chip>{m.makes}</Chip></div>
            {m.state === 'installed' ? <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.download)}. You can download it again later.`, ok: 'Delete', danger: true, run: async () => { await del('/audio/' + m.id); await refresh(); reload() } })}>Delete</button>
              : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                : <Btn busy="Starting" label={'Download ' + m.name} run={async () => { if (m.terms) setTerms(m); else await get(m) }}>Download {bytes(m.download)}</Btn>}
          </div>
          <p class="mut sm">{m.about} While it works it takes about {bytes(m.memory)} of memory.</p>
        </div>
      ))}</div>
      <p class="mut sm">These run beside your chat model, which keeps working. They give their memory back five minutes after they were last used.{data.engine_download > 0 && ` The first download also brings the program that runs them, ${bytes(data.engine_download)}.`}</p>
      {!speech && !!data.packages && <p class="mut sm">{data.packages} can make these too: download a package marked Music or Sound effects under <a href="#/models/find">Models</a>, then choose it as the <a href="#/engines">second model</a>, or use it in place of chat.</p>}
      {speech && !!data.packages && <p class="mut sm">{data.packages} can do this too: download a package marked Read aloud or Transcription under <a href="#/models/find">Models</a>, then choose it as the <a href="#/engines">second model</a>, or use it in place of chat.</p>}
      {models.some((m) => m.makes === 'Music') && <Credit />}
      {terms && <Terms model={terms} close={() => setTerms(null)} then={() => get(terms)} />}
    </section>
  )
}

/** Seconds as a person says them: "42 seconds", "2 minutes 5 seconds". */
const clock = (s: number) => {
  const part = (n: number, one: string) => n + ' ' + one + (n === 1 ? '' : 's')
  return s < 60 ? part(s, 'second') : part(Math.floor(s / 60), 'minute') + ' ' + part(s % 60, 'second')
}

/** How full the bar is. It slows down near the end, and only the sound itself fills it. */
const share = (elapsed: number, expected: number) => {
  const near = 0.9 * expected
  return elapsed < near ? elapsed / expected : 0.9 + 0.07 * (1 - Math.exp(-(elapsed - near) / (0.5 * expected)))
}

const left = (s: number) => s > 90 ? 'About ' + Math.round(s / 60) + ' minutes left.' : s > 45 ? 'About a minute left.' : s > 10 ? 'Less than a minute left.' : 'Almost done.'

/** The sound on the way. audio.cpp doesn't say how far it is, so halOS estimates. */
function Making({ since, stop }: { since: number; stop: () => void }) {
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { const t = setInterval(() => tick(undefined as never), 1000); return () => clearInterval(t) }, [])
  const { data } = useGet<AudioProgress>('/audio/progress', since, 2000)
  // When halOS began on it, by this browser's clock. Kept, so that the bar never jumps back.
  const began = useRef<number | null>(null)
  if (data?.making && began.current === null) began.current = Date.now() - data.making.elapsed * 1000
  const making = data?.making
  const elapsed = Math.max(0, Math.round((Date.now() - (began.current ?? since)) / 1000))
  return (
    <div class="c">
      <Bar part={making ? share(elapsed, making.expected) : null} label="Making the sound" />
      <div class="r">
        <span class="grow" role="status">{!making ? (data?.waiting ? 'Waiting for the sound before yours.' : 'Starting.')
          : elapsed > making.expected ? 'Taking longer than estimated.' : left(making.expected - elapsed)}</span>
        <button type="button" class="b" onClick={stop}>Stop</button>
      </div>
      <p class="mut sm">{clock(elapsed)} so far. {making && (making.learned ? 'The time left is an estimate from earlier sounds on this machine.' : 'The time left is a first guess. It gets better after a sound or two.')}</p>
    </div>
  )
}

export function Sounds() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not hear the last person's sounds.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { made.redraw = () => tick(undefined as never); resume(); return () => { made.redraw = () => {} } }, [])
  if (!overview) return <Wait />
  const all = makersFor(overview.makers, 'music', 'sounds')
  const jobs = (['music', 'sounds'] as const).filter((j) => all.some((x) => x.job === j))
  // A package the engine was switched to is what somebody wants to use.
  const job = jobs.find((j) => j === made.job) ?? all[0]?.job
  const here = all.filter((x) => x.job === job)
  const m = current(here, made.picked)
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  const music = job === 'music'
  return (
    <>
      {!m && <p class="mut lead">Describe a song or a sound, and a model on this machine makes it. It runs beside your chat model.</p>}
      {m?.engine === 'audio' && <Gone id="audio" />}
      {m && <section class="pn c">
        <div class="r"><h2 class="grow">{music ? 'Make music' : 'Make a sound effect'}</h2></div>
        {music && <p class="mut sm">A song can take a few minutes.</p>}
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); make(m) }}>
          {jobs.length > 1 && <label class="f">What to make<select class="in" value={job} onChange={(ev) => set('job', ev.currentTarget.value)}>
            {jobs.map((j) => <option key={j} value={j}>{j === 'music' ? 'Music' : 'Sound effects'}</option>)}
          </select></label>}
          <Picker all={here} now={m} set={(engine, model) => set('picked', { ...made.picked, engine, model })} />
          <label class="f">{music ? 'What should it sound like?' : 'What sound?'}
            <textarea class="in" rows={2} maxLength={2000} required placeholder={music ? 'Warm lo-fi hip hop with soft piano' : 'Heavy rain on a tin roof'} value={made.prompt} onInput={(ev) => set('prompt', ev.currentTarget.value)} /></label>
          <Fields wide p={made.picked} m={m} set={(values) => set('picked', { ...made.picked, values })} />
          <Fields wide={false} p={made.picked} m={m} set={(values) => set('picked', { ...made.picked, values })} />
          {made.busy ? <Making key={made.busy.since} since={made.busy.since} stop={() => { if (made.busy) drop(made.busy.ref); made.busy?.abort.abort(); set('busy', null) }} />
            : <div class="r"><button class="b p" disabled={!made.prompt.trim()}>{music ? 'Make music' : 'Make sound'}</button></div>}
          {made.error && <p class="err" role="alert">{made.error}</p>}
          {music && <Credit />}
        </form>
      </section>}
      {made.clips.length > 0 && <section class="pn c">
        <h2>Just made</h2>
        {made.unkept && <p class="err" role="alert">{made.unkept}</p>}
        <div class="rows">{made.clips.map((c) => (
          <div key={c.id} class="c">
            <b class="clip">{c.title}</b>
            <audio controls preload="metadata" src={c.url} aria-label={c.title} />
            <div class="r">
              <a class="b p" href={c.url} download={c.file}>Save</a>
              <button type="button" class="b d" aria-label={'Delete ' + c.title} onClick={async () => {
                try { if (c.kept) await deleteKept(c.kept); URL.revokeObjectURL(c.url); set('clips', made.clips.filter((x) => x !== c)) } catch (x) { say(explain(x), true) }
              }}>Delete</button>
            </div>
          </div>
        ))}</div>
        <p class="mut sm">What you make is kept under <a href="#/chat/artifacts">Artifacts</a>.{!isAdmin() && ' The admins of this machine can see it.'}</p>
      </section>}
      {isAdmin() && <Choose />}
    </>
  )
}
