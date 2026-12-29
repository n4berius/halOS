// LoRA adapters, inside the details of a model that takes them: which are on, and where more come from.
import { useState } from 'preact/hooks'
import { api, del, post, type AdapterFound, type AdapterHit, type AdapterOffer, type AdapterRepo, type Adapter, type Adapters, type Drive, type InstalledModel, type Share } from '../api'
import { bytes, num, plain } from '../format'
import { ask, explain, refresh, say, theEngine, useGet, useStore } from '../store'
import { Bar, Btn, Chip, Dialog, RemovedBanner, RemovedMark, Toggle, Wait } from '../ui'
import { Links } from './huggingface'

/** The adapters of this machine. It is asked again and again while one is on its way. */
export function useAdapters(watch: unknown) {
  const [often, setOften] = useState(0)
  const got = useGet<Adapters>('/adapters', watch, often)
  const wanted = got.data?.getting.some((g) => !g.failed) ? 1500 : 0
  if (wanted !== often) setOften(wanted)
  return got
}

/** Those that are on for a model. */
export const onFor = (all: Adapters | null, model: string) => all?.adapters.filter((a) => model in a.on).length ?? 0

export function ModelAdapters({ model, all, reload }: { model: InstalledModel; all: Adapters; reload: () => void }) {
  const { overview } = useStore()
  const [finding, setFinding] = useState(false)
  const able = all.models.find((m) => m.id === model.id)
  if (!able) return null
  if (able.why) return <div class="adapters"><h4>Adapters</h4><p class="mut sm">{able.why}</p></div>
  const now = theEngine(overview)
  // What apps send as "model", as far as it is known: only the engine that runs says it.
  const served = model.in_use && now?.id === able.engine ? now.model_name : ''
  // A Loom package also runs on the Loom engine, which takes none.
  const elsewhere = (model.engines?.length ?? 0) > 1
  const mine = all.adapters.filter((a) => a.fits.includes(model.id))
  return (
    <div class="adapters">
      <h4>Adapters</h4>
      <p class="mut sm">Small add-ons (LoRA) that change how this model answers. An app gets one by asking for {served ? <>the model <code class="mono">{served}:adapter-name</code></> : 'the model’s name, a colon and the adapter’s name'}. Without that, the model answers as before.{elsewhere && ' They work while this model runs on Halogen, not on Loom.'}{model.in_use && ' Turning one on or off restarts the engine.'}</p>
      {mine.length > 0 && <ul class="ml">{mine.map((a) => <One key={a.id} a={a} model={model} strength={!!able.strength} served={served} reload={reload} />)}</ul>}
      {all.getting.map((g) => (
        <div key={g.id} class="r">
          <div class="grow">
            <span class="sm">{g.failed ? 'Did not finish: ' : 'Downloading '}<b>{g.name}</b></span>
            {g.failed ? <p class="err"><Links text={g.failed} /></p> : <Bar part={g.total ? g.done / g.total : null} label={g.name} />}
          </div>
          <Btn label={(g.failed ? 'Clear ' : 'Stop ') + g.name} run={async () => { await del('/adapters/' + encodeURIComponent(g.id)); reload() }}>{g.failed ? 'Clear' : 'Stop'}</Btn>
        </div>
      ))}
      <div class="r"><button type="button" class="b" aria-label={'Add an adapter to ' + model.name} onClick={() => setFinding(true)}>Add an adapter</button></div>
      {finding && <Find model={model} close={() => setFinding(false)} added={reload} />}
    </div>
  )
}

function One({ a, model, strength, served, reload }: { a: Adapter; model: InstalledModel; strength: boolean; served: string; reload: () => void }) {
  const on = model.id in a.on
  const at = a.on[model.id] ?? 1
  const path = '/adapters/' + encodeURIComponent(a.id)
  const set = async (on: boolean, strength = at) => {
    await api('PUT', path, { model: model.id, on, strength })
    reload()
    await refresh()
  }
  const tried = (run: Promise<void>) => run.catch((e) => say(explain(e), true))
  const turn = (on: boolean) => {
    if (on && a.refusals_removed && !a.accepted) ask({ title: 'Turn on ' + a.name + '?', text: '', ok: 'Accept and turn on', removed: a.repo, run: () => set(true) })
    else void tried(set(on))
  }
  return (
    <li class="adapter">
      <div class="r">
        <Toggle on={on} set={turn} label={'Use ' + a.name} />
        <div class="grow">
          <span class="named">{a.refusals_removed && <RemovedMark accepted={a.accepted} />}<b>{a.name}</b></span>
          <p class="mut sm"><code class="mono">{served ? served + ':' : ':'}{a.id}</code> · {bytes(a.size)} · {a.repo.startsWith('_share/') ? 'Copied from a share' : <span class="mono">{a.repo}</span>}</p>
        </div>
        {on && strength && <label class="r sm"><span class="mut">Strength</span>
          <select class="in" style={{ width: 'auto' }} aria-label={'Strength of ' + a.name} value={String(at)} onChange={(e) => void tried(set(true, Number(e.currentTarget.value)))}>
            {[...new Set([0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, at])].sort((x, y) => x - y).map((v) => <option key={v} value={String(v)}>{num(v)}</option>)}
          </select></label>}
        <button type="button" class="b d" aria-label={'Delete ' + a.name} onClick={() => ask({ title: 'Delete ' + a.name + '?', text: `This frees ${bytes(a.size)}.${on ? ' The engine restarts if it is using it.' : ''}`, ok: 'Delete', danger: true, run: async () => { await del(path); reload(); await refresh() } })}>Delete</button>
      </div>
      {a.refusals_removed && !a.accepted && <RemovedBanner />}
      {a.problem && <p class="note wa">The engine didn’t load it: {a.problem}</p>}
    </li>
  )
}

/** Where a new one comes from: Hugging Face, or a folder of a share or a USB drive. */
function Find({ model, close, added }: { model: InstalledModel; close: () => void; added: () => void }) {
  const [from, setFrom] = useState<'hf' | 'share'>('hf')
  const done = () => { added(); close() }
  return (
    <Dialog title={'Add an adapter to ' + model.name} close={close}>
      <div class="seg" role="group" aria-label="Where from">{([['hf', 'Hugging Face'], ['share', 'Share or USB drive']] as const).map(([k, label]) => <button key={k} type="button" aria-pressed={from === k} onClick={() => setFrom(k)}>{label}</button>)}</div>
      {from === 'hf' ? <FromHub model={model} done={done} /> : <FromFolder model={model} done={done} />}
      <div class="r"><button type="button" class="b" onClick={close}>Close</button></div>
    </Dialog>
  )
}

function FromHub({ model, done }: { model: InstalledModel; done: () => void }) {
  const [q, setQ] = useState('')
  const [asked, setAsked] = useState('')
  const [open, setOpen] = useState('')
  const { data, error, reload } = useGet<{ base: string | null; found: AdapterHit[] }>('/adapters/search?model=' + encodeURIComponent(model.id) + '&q=' + encodeURIComponent(asked))
  // "owner/name" and a pasted page address open that repository.
  const repo = q.trim().replace(/^https?:\/\/(www\.)?huggingface\.co\//, '').match(/^([\w.-]+\/[\w.-]+)\/?$/)?.[1]
  return (
    <>
      <form class="r" onSubmit={(e) => { e.preventDefault(); if (repo) setOpen(repo); else setAsked(q.trim()) }}>
        <input class="in fill" value={q} onInput={(e) => setQ(e.currentTarget.value)} placeholder="Search, or paste owner/name" aria-label="Search adapters" />
        <button type="submit" class="b">Search</button>
      </form>
      {open && <Offers key={open} model={model} repo={open} done={done} />}
      {!data ? <Wait error={error} retry={reload} /> : <>
        <p class="mut sm">{data.base ? <>Adapters made for <span class="mono">{data.base}</span>. Not every one can be used here: open one to see.</> : 'halOS can’t tell what this model was made from. Paste the address of an adapter instead.'}</p>
        {data.base && !data.found.length && <p class="mut">Nothing found.</p>}
        <ul class="ml">{data.found.filter((h) => h.repo !== open).map((h) => (
          <li key={h.repo} class="adapter"><div class="r">
            <div class="grow"><span class="mono">{h.repo}</span><p class="mut sm">{plain(h.downloads, 'download')} {h.refusals_removed && <Chip kind="er">Refusals removed</Chip>}</p></div>
            <button type="button" class="b" aria-label={'Look at ' + h.repo} onClick={() => setOpen(h.repo)}>Look</button>
          </div></li>
        ))}</ul>
      </>}
    </>
  )
}

function Offers({ model, repo, done }: { model: InstalledModel; repo: string; done: () => void }) {
  const { data, error, reload } = useGet<AdapterRepo>('/adapters/repo?model=' + encodeURIComponent(model.id) + '&repo=' + encodeURIComponent(repo))
  const take = async (o: AdapterOffer) => {
    const run = async () => { await post('/adapters', { model: model.id, repo, path: o.path }); done() }
    if (data?.refusals_removed && !data.accepted) ask({ title: 'Download this adapter?', text: '', ok: 'Accept and download', removed: repo, run })
    else await run()
  }
  return (
    <div class="c box">
      <b class="mono">{repo}</b>
      {!data ? <Wait error={error} retry={reload} /> : <>
        {data.refusals_removed && <RemovedBanner />}
        {!data.found.length && <p class="mut">There is no adapter here that this model’s engine reads.</p>}
        {data.found.map((o) => (
          <div key={o.path} class="r">
            <div class="grow"><span class="mono sm">{o.path || 'The adapter'}</span>{o.why && <p class="mut sm">Can’t be used: {o.why}</p>}</div>
            {!o.why && <Btn kind="p" busy="Starting" label={'Download ' + (o.path || repo)} run={() => take(o)}>Download {bytes(o.size)}</Btn>}
          </div>
        ))}
      </>}
    </div>
  )
}

function FromFolder({ model, done }: { model: InstalledModel; done: () => void }) {
  const shares = useGet<Share[]>('/shares')
  const drives = useGet<Drive[]>('/usb')
  const [picked, pick] = useState('')
  const places = [...(shares.data ?? []).map((s) => ({ id: s.id, name: s.name })), ...(drives.data ?? []).filter((d) => !d.problem && !d.ejected).map((d) => ({ id: d.id, name: d.name + ' (USB)' }))]
  const place = places.find((p) => p.id === picked) ?? places[0]
  if (!shares.data) return <Wait error={shares.error} retry={shares.reload} />
  if (!place) return <p class="mut">Nothing is connected. Plug in a USB drive, or <a href="#/models/share">connect a shared folder</a>.</p>
  return (
    <>
      {places.length > 1 && <label class="r"><b>Look on</b><select class="in" style={{ width: 'auto', maxWidth: '100%' }} value={place.id} onChange={(e) => pick(e.currentTarget.value)}>{places.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</select></label>}
      <Folder key={place.id} id={place.id} model={model} done={done} />
    </>
  )
}

function Folder({ id, model, done }: { id: string; model: InstalledModel; done: () => void }) {
  const { data, error, reload } = useGet<{ found: AdapterFound[] }>('/shares/' + encodeURIComponent(id) + '/adapters')
  const format = model.engine === 'llama' ? 'gguf' : 'peft'
  if (!data) return <Wait error={error} retry={reload} />
  const found = data.found.filter((f) => f.format === format)
  return (
    <>
      {!found.length && <p class="mut">No adapter for this engine found there. It needs {format === 'gguf' ? 'a GGUF adapter file' : 'a folder with adapter_config.json and adapter_model.safetensors'}.</p>}
      <ul class="ml">{found.map((f) => (
        <li key={f.path} class="adapter"><div class="r">
          <div class="grow"><span class="mono">{f.path || 'The top folder'}</span><p class="mut sm">{bytes(f.size)}</p></div>
          <Btn busy="Copying" label={'Copy ' + (f.path || 'the adapter')} run={async () => { await post('/shares/' + encodeURIComponent(id) + '/adapters', { model: model.id, path: f.path }); say('Adapter copied'); done() }}>Copy</Btn>
        </div></li>
      ))}</ul>
    </>
  )
}
