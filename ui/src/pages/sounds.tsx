// Music and sound effects: describe one, listen to it, save it. The model that makes them takes the
// engine's one place, so chat waits while it runs.
import { useEffect, useReducer, useState } from 'preact/hooks'
import { post, type CatalogModel, type EngineSummary, type Models } from '../api'
import { Progress, use, wakeTime } from '../engine'
import { bytes, duration } from '../format'
import { isAdmin, say, signedOut, theEngine, useGet, useStore } from '../store'
import { Btn, Chip, Dialog, Fit, Form, Wait } from '../ui'
import { download, modelsWatch } from './models'

interface Clip { id: number; title: string; url: string; file: string }
// Kept outside the page, so that a sound goes on being made while you look at another one.
const made = {
  owner: '', clips: [] as Clip[], count: 0, busy: null as null | { since: number; usually: number; abort: AbortController }, error: '',
  prompt: '', lyrics: '', negative: '', seconds: { Music: 60, 'Sound effects': 5 } as Record<string, number>, bpm: '', best: false,
  redraw: () => {},
}
function forget() {
  made.busy?.abort.abort()
  made.clips.forEach((c) => URL.revokeObjectURL(c.url))
  Object.assign(made, { clips: [], busy: null, error: '', prompt: '', lyrics: '', negative: '', bpm: '' })
}

/** Seconds it usually takes, from what the packages' maker measured. */
const usually = (makes: string, seconds: number, best: boolean) => makes === 'Music' ? seconds * 1.4 + 10 : seconds * (best ? 6 : 2) + 8

async function make(e: EngineSummary) {
  const makes = e.model!.makes!
  const music = makes === 'Music'
  const prompt = made.prompt.trim()
  if (!prompt || made.busy) return
  const seconds = made.seconds[makes]
  const body = {
    model: e.model_name, input: prompt, seconds, response_format: 'wav',
    ...(music
      ? { lyrics: made.lyrics.trim() || '[Instrumental]', ...(Number(made.bpm) > 0 && { bpm: Math.round(Number(made.bpm)) }) }
      : { ...(made.negative.trim() && { negative_prompt: made.negative.trim() }), steps: made.best ? 100 : 50, tea_cache_l1_thresh: made.best ? 0 : 0.08 }),
  }
  const abort = new AbortController()
  const mine = (made.busy = { since: Date.now(), usually: usually(makes, seconds, made.best), abort })
  made.error = ''
  made.redraw()
  try {
    const r = await fetch('/v1/audio/speech', { method: 'POST', signal: abort.signal, headers: { 'content-type': 'application/json', 'x-halos': '1' }, body: JSON.stringify(body) })
    if (r.status === 401) signedOut()
    if (!r.ok) {
      const { error } = await r.json().catch(() => ({}))
      throw new Error((typeof error === 'string' ? error : error?.message) || 'The engine did not answer (' + r.status + ').')
    }
    const sound = await r.blob()
    if (made.busy !== mine) return
    const id = ++made.count
    const name = prompt.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'sound'
    made.clips = [{ id, title: prompt, url: URL.createObjectURL(sound), file: name + '.wav' }, ...made.clips]
  } catch (x) {
    if (made.busy !== mine) return
    if (!abort.signal.aborted) made.error = x instanceof TypeError ? 'The connection to halOS was lost.' : (x as Error).message
  }
  made.busy = null
  made.redraw()
}

/** A maker's terms, to read and accept before the download. */
export function Terms({ model, close }: { model: Pick<CatalogModel, 'id' | 'name' | 'terms' | 'download'>; close: () => void }) {
  const { data, error, reload } = useGet<{ text: string; url: string }>('/models/terms?repo=' + encodeURIComponent(model.terms!))
  const [yes, setYes] = useState(false)
  return (
    <Dialog title={'Terms of ' + model.name} close={close}>
      {!data ? <Wait error={error} retry={reload} /> : <>
        <p class="mut">Its maker allows its use only under these terms. <a href={data.url} target="_blank" rel="noreferrer">Read them on Hugging Face</a></p>
        <div class="terms box sm" tabIndex={0} role="region" aria-label="The terms">{data.text}</div>
        <Form ok={'Accept and download ' + bytes(model.download)} busy="Starting" disabled={!yes} onCancel={close} run={async () => {
          await post('/models/accept', { repo: 'terms:' + model.terms })
          await download({ catalog: model.id })
          close()
        }}>
          <label class="radio"><input type="checkbox" checked={yes} onChange={(e) => setYes(e.currentTarget.checked)} /><span>I have read these terms and accept them.</span></label>
        </Form>
      </>}
    </Dialog>
  )
}

/** For an admin: the models that make audio, to download or to switch to. */
function Choose({ now }: { now: EngineSummary | null }) {
  const { overview } = useStore()
  const { data, error, reload } = useGet<Models>('/models', modelsWatch(overview))
  const [terms, setTerms] = useState<CatalogModel | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  const all = data.recommended.filter((m) => m.makes)
  return (
    <section class="pn c">
      <h2>Models that make audio</h2>
      {!all.length && <p class="mut">The list comes from the community’s catalog on GitHub and isn’t here yet. Check the internet connection, and look again in a minute.</p>}
      <div class="rows">{all.map((m) => {
        const here = data.installed.find((x) => x.id === m.id)
        return (
          <div key={m.id} class="c">
            <div class="r">
              <div class="r grow"><b>{m.name}</b><Chip>{m.makes}</Chip>{m.state !== 'in_use' && <Fit est={m.estimate} />}</div>
              {m.state === 'in_use' ? <Chip kind="ok">In use</Chip>
                : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                  : here ? <Btn kind="p" busy="Starting" label={'Use ' + m.name} run={() => use(here, now)}>Use</Btn>
                    : <Btn busy="Starting" disabled={m.download >= data.disk.free} label={'Download ' + m.name} run={async () => { if (m.terms) setTerms(m); else await download({ catalog: m.id }) }}>Download {bytes(m.download)}</Btn>}
            </div>
            <p class="mut sm">{m.text}</p>
          </div>
        )
      })}</div>
      <p class="mut sm">The engine runs one model at a time, so chat stops while one of these runs. Switch back under <a href="#/models/installed">Models</a>. Halogen’s documentation doesn’t list these packages as supported yet, so one may fail to start.</p>
      {terms && <Terms model={terms} close={() => setTerms(null)} />}
    </section>
  )
}

function Seconds({ now }: { now: number }) {
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { const t = setInterval(() => tick(undefined as never), 1000); return () => clearInterval(t) }, [])
  return <>{duration(Math.max(1, Math.round((Date.now() - now) / 1000)))}</>
}

export function Sounds() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not hear the last person's sounds.
  if (session?.user && made.owner !== session.user.name) { forget(); made.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  useEffect(() => { made.redraw = () => tick(undefined as never); return () => { made.redraw = () => {} } }, [])
  if (!overview) return <Wait />
  const e = theEngine(overview)
  const makes = e?.model?.makes ?? null
  const ready = !!makes && (e!.state === 'running' || e!.state === 'asleep')
  const set = <K extends keyof typeof made>(k: K, v: (typeof made)[K]) => { made[k] = v; tick(undefined as never) }
  const music = makes === 'Music'
  // The engine can't do this yet: say so, and give the way back to chat.
  if (e && !e.audio) return (
    <section class="pn c">
      <h2>Not possible yet</h2>
      <p>{e.name} {e.version} can’t make music or sound effects. halOS turns this page on when a newer version can.</p>
      <p class="mut">Nothing is wrong with your machine. A model you downloaded stays, and you can delete it under Models.</p>
      {makes && isAdmin() && <p>To chat, <a href="#/models/installed">switch to a chat model</a>.</p>}
    </section>
  )
  return (
    <>
      {!makes && <p class="mut lead">Describe a song or a sound, and a model on this machine makes it.</p>}
      {makes && !ready && <section class="pn c">
        <h2>{e!.model!.name} isn’t ready</h2>
        {['installing', 'starting'].includes(e!.state) ? <Progress e={e!} /> : <p class="mut">{e!.message || 'The engine is stopped.'} {isAdmin() && <a href="#/engines">Open Engines</a>}</p>}
      </section>}
      {ready && <section class="pn c">
        <div class="r"><h2 class="grow">{music ? 'Make music' : 'Make a sound effect'}</h2><span class="mut sm">{e!.model!.name}</span></div>
        <form class="c" onSubmit={(ev) => { ev.preventDefault(); make(e!) }}>
          <label class="f">{music ? 'What should it sound like?' : 'What sound?'}
            <textarea class="in" rows={2} maxLength={2000} required placeholder={music ? 'Warm lo-fi hip hop with soft piano' : 'Heavy rain on a tin roof'} value={made.prompt} onInput={(ev) => set('prompt', ev.currentTarget.value)} /></label>
          {music ? <label class="f">Lyrics
            <textarea class="in" rows={4} maxLength={5000} placeholder={'[Verse]\nLeave empty for music without singing'} value={made.lyrics} onInput={(ev) => set('lyrics', ev.currentTarget.value)} /></label>
            : <label class="f">Leave out (optional)<input class="in" maxLength={1000} placeholder="Voices, music" value={made.negative} onInput={(ev) => set('negative', ev.currentTarget.value)} /></label>}
          <div class="r">
            <label class="f grow">Length<select class="in" value={made.seconds[makes]} onChange={(ev) => set('seconds', { ...made.seconds, [makes]: Number(ev.currentTarget.value) })}>
              {(music ? [30, 60, 120, 180] : [2, 5, 10, 20, 30]).map((s) => <option key={s} value={s}>{s < 60 ? s + ' seconds' : s / 60 + (s === 60 ? ' minute' : ' minutes')}</option>)}
            </select></label>
            {music ? <label class="f grow">Beats a minute (optional)<input class="in" type="number" inputMode="numeric" min={40} max={240} placeholder="The model chooses" value={made.bpm} onInput={(ev) => set('bpm', ev.currentTarget.value)} /></label>
              : <label class="f grow">Quality<select class="in" value={made.best ? 'best' : 'quick'} onChange={(ev) => set('best', ev.currentTarget.value === 'best')}><option value="quick">Quick</option><option value="best">Best, about 3 times as long</option></select></label>}
          </div>
          {e!.state === 'asleep' && !made.busy && <p class="mut sm">The model is asleep. It wakes first, which takes {wakeTime(e!)}.</p>}
          {made.busy ? <div class="r" role="status">
            <span class="spin" /><span class="grow">Making it. <Seconds now={made.busy.since} /> so far, usually about {duration(Math.round(made.busy.usually))}.</span>
            <button type="button" class="b" onClick={() => { made.busy?.abort.abort(); set('busy', null) }}>Stop</button>
          </div> : <div class="r"><button class="b p" disabled={!made.prompt.trim()}>{music ? 'Make music' : 'Make sound'}</button></div>}
          {made.error && <p class="err" role="alert">{made.error}</p>}
        </form>
      </section>}
      {made.clips.length > 0 && <section class="pn c">
        <h2>Your sounds</h2>
        <div class="rows">{made.clips.map((c) => (
          <div key={c.id} class="c">
            <b class="clip">{c.title}</b>
            <audio controls preload="metadata" src={c.url} aria-label={c.title} />
            <div class="r">
              <a class="b p" href={c.url} download={c.file}>Save</a>
              <button type="button" class="b d" aria-label={'Remove ' + c.title} onClick={() => { URL.revokeObjectURL(c.url); set('clips', made.clips.filter((x) => x !== c)); say('Removed') }}>Remove</button>
            </div>
          </div>
        ))}</div>
        <p class="mut sm">These stay only while this page is open in your browser. Save the ones you want to keep.</p>
      </section>}
      {isAdmin() && <Choose now={e} />}
    </>
  )
}
