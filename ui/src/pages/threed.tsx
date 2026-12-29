// 3D models: give a picture of an object and get it as a .glb file. A package that Halogen runs in
// place of the chat model makes it, so chat waits while one is loaded.
import { useEffect, useReducer, useState } from 'preact/hooks'
import { del, post, type CatalogModel, type Maker, type Models } from '../api'
import { bytes } from '../format'
import { deleteKept, keptOf } from '../kept'
import { drop, named, newRef, waiting, whole } from '../making'
import { bodyOf, current, Fields, makersFor, nothingPicked, Picker } from '../pick'
import { ask, explain, isAdmin, signingOut, refresh, say, signedOut, useGet, useStore } from '../store'
import { Btn, Chip, Wait } from '../ui'
import { Turn3d } from '../turn3d'
import { asSource, Seconds } from './pictures'
import { Terms } from './sounds'

/** The sides a set of pictures is taken from, in the order the model wants them. */
const SIDES: Record<number, string[]> = {
  4: ['Front', 'Right', 'Back', 'Left'],
  6: ['Front', 'Front right', 'Back right', 'Back', 'Back left', 'Front left'],
  8: ['Front', 'Front right', 'Right', 'Back right', 'Back', 'Back left', 'Left', 'Front left'],
}

interface Made { id: number; title: string; url: string; file: string; kept?: string /* its id in Artifacts */ }
// Kept outside the page, so that a model goes on being made while you look at another one.
const made = {
  owner: '', models: [] as Made[], count: 0, busy: null as null | { since: number; abort: AbortController; ref: string }, error: '',
  one: '', views: [] as string[], sides: 4, name: '', picked: nothingPicked(), unkept: '',
  redraw: () => {},
}
function forget() {
  made.busy?.abort.abort()
  made.models.forEach((m) => URL.revokeObjectURL(m.url))
  Object.assign(made, { models: [], busy: null, error: '', one: '', views: [], name: '', picked: nothingPicked(), unkept: '' })
}
signingOut.add(forget)

const plain = (data: string) => data.slice(data.indexOf(',') + 1)

async function make(m: Maker) {
  if (made.busy) return
    const title = made.name || '3D model'
    const body: Record<string, unknown> = { ...bodyOf(made.picked, m, ''), title }
    delete body.input
    if (m.views) body.images = made.views.slice(0, made.sides).map(plain)
    else body.image = plain(made.one)
    const ref = newRef()
    await take(ref, title, 0, (signal) => fetch('/v1/3d/generations', { method: 'POST', signal, headers: { 'content-type': 'application/json', 'x-halos': '1', ...named('mesh', ref, title) }, body: JSON.stringify(body) }))
}

/** Waits for the model of a request and shows it. `ask` is null when the page didn't send it. */
async function take(ref: string, title: string, seconds: number, ask: ((signal: AbortSignal) => Promise<Response>) | null) {
  const abort = new AbortController()
  const mine = (made.busy = { since: Date.now() - seconds * 1000, abort, ref })
  made.error = ''
  made.unkept = ''
  made.redraw()
  try {
    const r = await whole(ref, ask, abort.signal)
    if (r.status === 401) signedOut()
    const answer = await r.blob()
    if (!r.ok || await answer.slice(0, 4).text() !== 'glTF') {
      const { error } = await answer.text().then(JSON.parse).catch(() => ({}))
      throw new Error((typeof error === 'string' ? error : error?.message) || 'No 3D model came back (' + r.status + ').')
    }
    const { ids, why } = await keptOf(ref, 1)
    if (made.busy !== mine) return
    made.unkept = why
    const name = title.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || '3d-model'
    const url = URL.createObjectURL(answer.slice(0, answer.size, 'model/gltf-binary'))
    made.models = [{ id: ++made.count, title, url, file: name + '.glb', kept: ids[0] }, ...made.models]
  } catch (x) {
    if (made.busy !== mine) return
    if (!abort.signal.aborted) made.error = (x as Error).message
  }
  made.busy = null
  made.redraw()
}

/** Takes up what halOS went on making while the page was away. */
async function resume() {
  for (const w of await waiting('mesh')) {
    if (made.busy) return
    await take(w.id, w.about, w.seconds, null)
  }
}

/** For an admin: the models that make 3D models, to download or to delete. */
function Choose() {
  const { overview } = useStore()
  const jobs = overview?.jobs.filter((j) => j.kind === 'model').map((j) => j.id + j.state).join()
  const { data, error, reload } = useGet<Models>('/models', jobs + '|' + overview?.makers.length)
  const [terms, setTerms] = useState<CatalogModel | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  const all = data.recommended.filter((m) => m.makes === '3D models')
  const get = async (m: CatalogModel) => { await post('/models/download', { catalog: m.id }); await refresh(); reload() }
  return (
    <section class="pn c">
      <h2>Models that make 3D models</h2>
      {!all.length && <p class="mut">None are listed. They need Halogen Flash Server 0.26.0 or newer, under <a href="#/engines">Engines</a>, and a connection to Hugging Face.</p>}
      <div class="rows">{all.map((m) => (
        <div key={m.id} class="c">
          <div class="r">
            <div class="r grow"><b>{m.name}</b>{m.id === 'loom-3d-pixal3d' && <Chip>Start here</Chip>}</div>
            {m.state === 'installed' ? <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.download)}. You can download it again later.`, ok: 'Delete', danger: true, run: async () => { await del('/models/' + m.id); await refresh(); reload() } })}>Delete</button>
              : m.state === 'in_use' ? <Chip kind="ok">Loaded</Chip>
                : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                  : <Btn busy="Starting" label={'Download ' + m.name} run={async () => { if (m.terms) setTerms(m); else await get(m) }}>Download {bytes(m.download)}</Btn>}
          </div>
          <p class="mut sm">{m.text}</p>
        </div>
      ))}</div>
      <p class="mut sm">While one works it takes about 32 GB of memory.</p>
      {terms && <Terms model={terms} close={() => setTerms(null)} then={() => get(terms)} />}
    </section>
  )
}

/** Loading a model in place of chat, and bringing chat back. */
function Loaded({ m }: { m: Maker }) {
  const { overview } = useStore()
  const engine = overview?.engines.find((e) => e.id === m.engine)
  const use = async (id: string, model: string) => { await post('/engines/' + id + '/use', { model }); await refresh() }
  if (!m.loaded) return (
    <div class="r">
      <p class="note wa grow">{isAdmin() ? 'Load this model to use it. Chat waits while it is loaded.' : 'An admin has to load this model before you can use it.'}</p>
      {isAdmin() && <Btn kind="p" busy="Loading" run={() => use(m.engine, m.id)}>Load it</Btn>}
    </div>
  )
  return (
    <div class="r">
      <p class="note wa grow">{engine?.state === 'running' || engine?.state === 'asleep' ? 'Chat is paused while a 3D model maker is loaded.' : engine?.state === 'failed' ? m.name + ' didn’t start. Look under Engines.' : 'Loading ' + m.name + '. This can take a few minutes.'}</p>
      {isAdmin() && (m.back ? <Btn busy="Loading" label={'Go back to chat with ' + m.back.name} run={() => use(m.back!.engine, m.back!.id)}>Go back to chat</Btn> : <a class="b" href="#/models/installed">Choose a chat model</a>)}
    </div>
  )
}

export function ThreeD() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's models.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { made.redraw = () => tick(undefined as never); resume(); return () => { made.redraw = () => {} } }, [])
  if (!overview) return <Wait />
  const models = makersFor(overview.makers, 'mesh')
  // Without a choice, the one that is loaded.
  const m = models.length ? current(made.picked.model ? models : [...models].sort((a, b) => Number(b.loaded) - Number(a.loaded)), made.picked) : undefined
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  const pictures = m?.views ? SIDES[made.sides].map((_, i) => made.views[i] ?? '') : [made.one]
  const ready = !!m?.loaded && pictures.every((p) => p)
  const pick = async (file: File | undefined, side: number) => {
    if (!file) return
    try {
      const data = await asSource(file)
      if (side === 0) made.name = file.name.replace(/\.[^.]+$/, '')
      if (m?.views) { const views = [...made.views]; views[side] = data; set('views', views) } else set('one', data)
    } catch { say('halOS can’t open ' + file.name + '. Try a JPEG or PNG picture.', true) }
  }
  const input = (side: number, label: string) => <input class="in" type="file" accept="image/*" aria-label={label} onChange={(ev) => { pick(ev.currentTarget.files?.[0], side); ev.currentTarget.value = '' }} />
  return (
    <>
      {!m && <p class="mut lead">Give a picture of an object, and a model on this machine makes a 3D model of it. Chat waits while it does.{!isAdmin() && ' An admin has to download one first.'}</p>}
      {m && <section class="pn c">
        <h2>Make a 3D model</h2>
        <p class="mut sm">This is new and not yet tried on real hardware.</p>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); if (ready) make(m) }}>
          <Picker all={models} now={m} set={(engine, model) => set('picked', { ...made.picked, engine, model })} note={<Loaded m={m} />} />
          {m.views ? <>
            <p class="sm">Pictures of the same object from all around it, taken at eye level and evenly spaced, the front first. “Right” is the side on the right in the front picture.</p>
            <label class="f">How many sides<select class="in" value={made.sides} onChange={(ev) => set('sides', Number(ev.currentTarget.value))}>{[4, 6, 8].map((n) => <option key={n} value={n}>{n}</option>)}</select></label>
            <div class="sides">{SIDES[made.sides].map((side, i) => (
              <div key={side} class="c"><span class="sm">{side}</span>{pictures[i] && <img class="source" src={pictures[i]} alt={side} />}{input(i, side + ' picture')}</div>
            ))}</div>
          </> : <>
            <label class="f">A picture of one object{input(0, 'A picture of one object')}</label>
            <div class="r">{made.one && <img class="source" src={made.one} alt="The object" />}<span class="mut sm grow">The whole object, on a plain background, works best. You can also make one under <a href="#/chat/pictures">Pictures</a> first.</span></div>
          </>}
          <Fields p={made.picked} m={m} set={(values) => set('picked', { ...made.picked, values })} wide={false} />
          {made.busy ? <div key="busy" class="r" role="status">
            <span class="spin" /><span class="grow">Making it. <Seconds now={made.busy.since} /> so far.</span>
            <button type="button" class="b" onClick={() => { if (made.busy) drop(made.busy.ref); made.busy?.abort.abort(); set('busy', null) }}>Stop</button>
          </div> : <div key="go" class="r"><button class="b p" disabled={!ready}>Make 3D model</button></div>}
          {made.error && <p class="err" role="alert">{made.error}</p>}
        </form>
      </section>}
      {made.models.length > 0 && <section class="pn c">
        <h2>Just made</h2>
        {made.unkept && <p class="err" role="alert">{made.unkept}</p>}
        {made.models.map((x, i) => (
          <div key={x.id} class="c">
            {/* A browser draws only so many at once. */}
            {i === 0 && <Turn3d url={x.url} name={x.title} />}
            <div class="r">
              <span class="grow clip sm">{x.file}</span>
              <a class="b p" href={x.url} download={x.file}>Save .glb file</a>
              <button type="button" class="b d" aria-label={'Delete ' + x.title} onClick={async () => {
                try { if (x.kept) await deleteKept(x.kept); URL.revokeObjectURL(x.url); set('models', made.models.filter((y) => y !== x)) } catch (e) { say(explain(e), true) }
              }}>Delete</button>
            </div>
          </div>
        ))}
        <p class="mut sm">What you make is kept under <a href="#/chat/artifacts">Artifacts</a>.{!isAdmin() && ' The admins of this machine can see it.'}</p>
      </section>}
      {isAdmin() && <Choose />}
    </>
  )
}
