// Pictures: describe one, or give one and say what to change. stable-diffusion.cpp makes them beside
// the model that chats, so chat goes on meanwhile.
import { useEffect, useReducer, useState } from 'preact/hooks'
import { del, post, type Maker, type PictureModel, type PictureModels } from '../api'
import { Gone } from '../engine'
import { bytes, duration } from '../format'
import { deleteKept, keptOf } from '../kept'
import { drop, named, newRef, waiting, whole } from '../making'
import { current, headersFor, makersFor, nothingPicked, Picker } from '../pick'
import { ask, explain, isAdmin, signingOut, refresh, say, signedOut, useGet, useStore } from '../store'
import { LONGEST, SHORTEST, STEP, sizeProblem } from '../size'
import { Btn, Chip, Wait } from '../ui'

interface Made { id: number; title: string; url: string; file: string; kept?: string /* its id in Artifacts */ }
// Kept outside the page, so that a picture goes on being made while you look at another one.
const made = {
  owner: '', pictures: [] as Made[], count: 0, busy: null as null | { since: number; abort: AbortController; ref: string }, error: '',
  prompt: '', from: '', size: '1024x1024', width: '1024', height: '1024', n: 1, picked: nothingPicked(), unkept: '',
  redraw: () => {},
}
function forget() {
  made.busy?.abort.abort()
  Object.assign(made, { pictures: [], busy: null, error: '', prompt: '', from: '', picked: nothingPicked(), unkept: '' })
}
signingOut.add(forget)

const shape = (size: string) => {
  const [w, h] = size.split('x').map(Number)
  return w === h ? 'Square' : w > h ? 'Wide' : 'Tall'
}

/** The longest side of a picture that is sent to be changed. */
const SIDE = 1536

/** A picture file as a PNG no larger than the server takes, or nothing when the browser can't open it. */
export async function asSource(file: File) {
  const from = await createImageBitmap(file)
  const by = Math.min(1, SIDE / Math.max(from.width, from.height))
  const c = document.createElement('canvas')
  c.width = Math.max(1, Math.round(from.width * by)); c.height = Math.max(1, Math.round(from.height * by))
  c.getContext('2d')!.drawImage(from, 0, 0, c.width, c.height)
  return c.toDataURL('image/png')
}

/** The file in a data: address. The page may not fetch one, so it is read by hand. */
function fileIn(url: string) {
  const [head, data] = url.split(',')
  return new Blob([Uint8Array.from(atob(data), (c) => c.charCodeAt(0))], { type: head.slice(5).split(';')[0] })
}

async function make(m: Maker) {
  const model = m.id
  const prompt = made.prompt.trim()
  if (!prompt || made.busy) return
  const ref = newRef()
  await take(ref, prompt, 0, (signal) => {
    const headers: Record<string, string> = { 'x-halos': '1', ...named('pictures', ref, prompt), ...headersFor(m) }
    let url = '/v1/images/generations'
    let body: BodyInit
    if (made.from) {
      url = '/v1/images/edits'
      const form = new FormData()
      form.set('model', model); form.set('prompt', prompt); form.set('n', String(made.n))
      form.append('image[]', fileIn(made.from), 'picture.png')
      body = form
    } else {
      headers['content-type'] = 'application/json'
      body = JSON.stringify({ model, prompt, n: made.n, size: made.size === 'custom' ? Number(made.width) + 'x' + Number(made.height) : made.size })
    }
    return fetch(url, { method: 'POST', signal, headers, body })
  })
}

/** Waits for the pictures of a request and shows them. `ask` is null when the page didn't send it. */
async function take(ref: string, prompt: string, seconds: number, ask: ((signal: AbortSignal) => Promise<Response>) | null) {
  const abort = new AbortController()
  const mine = (made.busy = { since: Date.now() - seconds * 1000, abort, ref })
  made.error = ''
  made.unkept = ''
  made.redraw()
  try {
    const r = await whole(ref, ask, abort.signal)
    if (r.status === 401) signedOut()
    const answer = await r.json().catch(() => ({}))
    const data: { b64_json: string }[] = r.ok && Array.isArray(answer.data) ? answer.data : []
    if (!data.length) {
      const { error } = answer
      throw new Error((typeof error === 'string' ? error : error?.message) || 'No picture came back (' + r.status + ').')
    }
    const { ids, why } = await keptOf(ref, data.length)
    if (made.busy !== mine) return
    made.unkept = why
    const name = prompt.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'picture'
    made.pictures = [...data.map((x, i) => {
      const id = ++made.count
      return { id, title: prompt, url: 'data:image/png;base64,' + x.b64_json, file: name + '-' + id + '.png', kept: ids.length === data.length ? ids[i] : undefined }
    }), ...made.pictures]
  } catch (x) {
    if (made.busy !== mine) return
    if (!abort.signal.aborted) made.error = (x as Error).message
  }
  made.busy = null
  made.redraw()
}

/** Takes up what halOS went on making while the page was away. */
async function resume() {
  for (const w of await waiting('pictures')) {
    if (made.busy) return
    await take(w.id, w.about, w.seconds, null)
  }
}

/** For an admin: the models that make pictures, to download or to delete. */
function Choose() {
  const { overview } = useStore()
  const jobs = overview?.jobs.filter((j) => j.kind === 'model').map((j) => j.id + j.state).join()
  const { data, error, reload } = useGet<PictureModels>('/images', jobs + '|' + overview?.images.length)
  if (!data) return <Wait error={error} retry={reload} />
  const get = async (m: PictureModel) => { await post('/images/' + m.id + '/download'); await refresh(); reload() }
  return (
    <section class="pn c">
      <h2>Models that make pictures</h2>
      <div class="rows">{data.models.map((m) => (
        <div key={m.id} class="c">
          <div class="r">
            <div class="r grow"><b>{m.name}</b>{m.changes && <Chip>{m.new_pictures ? 'Changes pictures' : 'Only changes pictures'}</Chip>}</div>
            {m.state === 'installed' ? <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.download)}. You can download it again later.`, ok: 'Delete', danger: true, run: async () => { await del('/images/' + m.id); await refresh(); reload() } })}>Delete</button>
              : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                : <Btn busy="Starting" label={'Download ' + m.name} run={() => get(m)}>Download {bytes(m.download)}</Btn>}
          </div>
          <p class="mut sm">{m.about} While it makes something it takes about {bytes(m.memory)} of memory.</p>
        </div>
      ))}</div>
      <p class="mut sm">These run beside your chat model, which keeps working. They give their memory back five minutes after the last picture.{data.engine_download > 0 && ` The first download also brings the program that runs them, ${bytes(data.engine_download)}.`} Not yet tried on real hardware.</p>
    </section>
  )
}

export function Seconds({ now }: { now: number }) {
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { const t = setInterval(() => tick(undefined as never), 1000); return () => clearInterval(t) }, [])
  return <>{duration(Math.max(1, Math.round((Date.now() - now) / 1000)))}</>
}

export function Pictures() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's pictures.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  const [zoom, setZoom] = useState(0)
  useEffect(() => { made.redraw = () => tick(undefined as never); resume(); return () => { made.redraw = () => {} } }, [])
  if (!overview) return <Wait />
  const models = makersFor(overview.makers, 'pictures')
  const m = current(models, made.picked)
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  if (made.from && !m?.changes) made.from = ''
  // A shape this model doesn't draw.
  if (m && made.size !== 'custom' && !m.sizes?.includes(made.size)) made.size = m.sizes?.[0] ?? '1024x1024'
  if (made.size === 'custom' && m && !m.custom) made.size = m.sizes?.[0] ?? '1024x1024'
  // Some only change pictures: theirs has to be there first.
  const needs = !!m && !m.new_pictures && !made.from
  const custom = !!m?.new_pictures && !made.from && made.size === 'custom'
  const wrong = custom ? sizeProblem(made.width, made.height) : ''
  const source = async (file?: File) => {
    if (!file) return
    try { set('from', await asSource(file)) } catch { say('halOS can’t open ' + file.name + '. Try a JPEG or PNG picture.', true) }
  }
  return (
    <>
      {!m && <p class="mut lead">Describe a picture, and a model on this machine makes it. It runs beside your chat model.</p>}
      {m?.engine === 'images' && <Gone id="images" />}
      {m && <section class="pn c">
        <div class="r"><h2 class="grow">{made.from || m.new_pictures === false ? 'Change a picture' : 'Make a picture'}</h2></div>
        <p class="mut sm">This is new and not yet tried on real hardware.</p>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); if (!needs && !wrong) make(m) }}>
          <Picker all={models} now={m} set={(engine, model) => set('picked', { ...made.picked, engine, model })} />
          {made.from && <div class="r"><img class="source" src={made.from} alt="The picture to change" /><button type="button" class="b" onClick={() => set('from', '')}>{m.new_pictures ? 'Make a new one instead' : 'Choose another one'}</button></div>}
          <label class="f">{made.from || !m.new_pictures ? 'What should change?' : 'What should it show?'}
            <textarea class="in" rows={3} maxLength={2000} required placeholder={made.from || !m.new_pictures ? 'Make the bicycle blue' : 'A red bicycle leaning on a yellow wall'} value={made.prompt} onInput={(ev) => set('prompt', ev.currentTarget.value)} /></label>
          {!made.from && m.changes && <label class="f">{m.new_pictures ? 'Or change a picture of yours' : 'The picture to change'}<input class="in" type="file" accept="image/*" onChange={(ev) => { source(ev.currentTarget.files?.[0]); ev.currentTarget.value = '' }} /></label>}
          <div class="r">
            {!made.from && m.new_pictures && <label class="f grow">Shape<select class="in" value={made.size} onChange={(ev) => set('size', ev.currentTarget.value)}>
              {m.sizes?.map((x) => <option key={x} value={x}>{shape(x)}</option>)}{m.custom && <option value="custom">Custom size</option>}
            </select></label>}
            <label class="f grow">How many<select class="in" value={made.n} onChange={(ev) => set('n', Number(ev.currentTarget.value))}>
              {[1, 2, 4].map((n) => <option key={n} value={n}>{n}</option>)}
            </select></label>
          </div>
          {custom && <>
            <div class="r">{(['width', 'height'] as const).map((side) => <label key={side} class="f grow">{side === 'width' ? 'Width' : 'Height'}
              <input class="in" type="number" inputMode="numeric" min={SHORTEST} max={LONGEST} step={STEP} aria-invalid={!!wrong} value={made[side]} onInput={(ev) => set(side, ev.currentTarget.value)} /></label>)}</div>
            <p class={wrong ? 'err' : 'mut sm'} role={wrong ? 'alert' : undefined}>{wrong || `In dots, ${SHORTEST} to ${LONGEST} a side, in steps of ${STEP}. Larger pictures take longer and more memory.`}</p>
          </>}
          {made.busy ? <div key="busy" class="r" role="status">
            <span class="spin" /><span class="grow">Making it. <Seconds now={made.busy.since} /> so far.</span>
            <button type="button" class="b" onClick={() => { if (made.busy) drop(made.busy.ref); made.busy?.abort.abort(); set('busy', null) }}>Stop</button>
          </div> : <div key="go" class="r"><button class="b p" disabled={!made.prompt.trim() || needs || !!wrong}>{made.from || !m.new_pictures ? 'Change it' : 'Make picture'}</button></div>}
          {made.error && <p class="err" role="alert">{made.error}</p>}
        </form>
      </section>}
      {made.pictures.length > 0 && <section class="pn c">
        <h2>Just made</h2>
        {made.unkept && <p class="err" role="alert">{made.unkept}</p>}
        <div class="gallery">{made.pictures.map((p) => (
          <figure key={p.id} class={'c' + (zoom === p.id ? ' big' : '')}>
            <button type="button" class="view" aria-pressed={zoom === p.id} title={zoom === p.id ? 'Smaller' : 'Larger'} onClick={() => setZoom(zoom === p.id ? 0 : p.id)}><img src={p.url} alt={p.title} /></button>
            <figcaption class="clip sm">{p.title}</figcaption>
            <div class="r">
              <a class="b p" href={p.url} download={p.file}>Save</a>
              {m?.changes && <button type="button" class="b" onClick={() => { made.from = p.url; set('prompt', ''); scrollTo({ top: 0 }) }}>Change</button>}
              <button type="button" class="b d" aria-label={'Delete ' + p.title} onClick={async () => {
                try { if (p.kept) await deleteKept(p.kept); set('pictures', made.pictures.filter((x) => x !== p)) } catch (x) { say(explain(x), true) }
              }}>Delete</button>
            </div>
          </figure>
        ))}</div>
        <p class="mut sm">What you make is kept under <a href="#/chat/artifacts">Artifacts</a>.{!isAdmin() && ' The admins of this machine can see it.'}</p>
      </section>}
      {isAdmin() && <Choose />}
    </>
  )
}
