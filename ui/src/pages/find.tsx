// Get models: what halOS knows for each engine, what people download most, and Hugging Face's search.
// Everything is one list, grouped by engine or by model. What is here already is not offered again.
import { useState } from 'preact/hooks'
import type { ComponentChildren } from 'preact'
import { get, post, type AudioModel, type AudioModels, type CatalogModel, type InstalledModel, type Job, type Models, type PictureModel, type PictureModels, type SearchHit } from '../api'
import { use } from '../engine'
import { bytes, gib, num, plain } from '../format'
import { ModelPrice } from '../money'
import { go, refresh, theEngine, useGet, useStore } from '../store'
import { Btn, Chip, Fit, MemoryMap, RemovedBanner, RemovedMark } from '../ui'
import { FilterBar, GroupBy, NOTHING, Params, Size, matches, narrowed, short, type Facts, type Filter, type Group, enginesOf, under } from './filters'
import { Links, WantToken } from './huggingface'
import { Repo, modelJobs, sameRepo, twins, wanted, Tags } from './models'
import { Terms, audioUse } from './sounds'
import { Sources } from './sources'

type Item = Facts & { key: string; repo: string; rank: number; downloads: number } & (
  { from: 'catalog'; m: CatalogModel } | { from: 'beside'; kind: 'images' | 'audio'; m: PictureModel | AudioModel; program: number } | { from: 'hit'; h: SearchHit })

/** Engines that run beside the chat model, and aren't chosen like one. */
const BESIDE: [string, string, string][] = [
  ['images', 'stable-diffusion.cpp', 'Makes pictures, under Chat, beside your chat model.'],
  ['audio', 'audio.cpp', 'Makes music and sound effects, under Chat, beside your chat model.'],
]
const FIRST = 3
const MANY = 20
const UNFINISHED: Partial<Record<Job['state'], string>> = { running: 'Downloading', paused: 'Paused', failed: 'Did not finish' }
// Accepts "owner/name" and a pasted page address.
const asRepo = (q: string) => q.trim().replace(/^https?:\/\/(www\.)?huggingface\.co\//, '').split(/[?#]/)[0].match(/^([\w.-]+\/[\w.-]+)(\/(tree|blob|resolve)\/.*)?\/?$/)?.[1] ?? null

const catalog = (m: CatalogModel, rank: number): Item => ({
  from: 'catalog', m, key: m.engine + '/' + m.id, rank, downloads: 0, name: m.name, repo: m.repo, family: m.family, maker: m.repo.split('/')[0], engine: m.engine, engines: m.engines,
  kinds: m.makes ? [m.makes] : ['Chat', ...(m.tags.includes('Reads images') ? ['Reads images'] : []), ...((m.context ?? 0) >= 1_000_000 ? ['Long context'] : [])],
  params: m.params, active: m.active, bytes: m.download || null, fit: m.estimate.verdict, removed: m.refusals_removed, words: m.tags.join(' '),
})

function beside(kind: 'images' | 'audio', data: PictureModels | AudioModels, total: number): Item[] {
  return data.models.map((m, i): Item => ({
    from: 'beside', kind, m, program: data.engine_download, key: kind + '/' + m.id, rank: i, downloads: 0, name: m.name, repo: '', family: '', maker: '', engine: kind,
    kinds: 'makes' in m ? [m.makes] : ['Pictures'], bytes: m.download, removed: false,
    fit: m.memory > total * 2 ** 30 ? 'too_big' : 'fits',
  }))
}

/** `total` is the machine's memory in GiB. */
function found(h: SearchHit, total: number): Item {
  const [maker, name] = h.repo.split('/')
  const about = h.about ?? null
  const gibs = about === null ? null : about / 2 ** 30
  return {
    from: 'hit', h, key: h.repo, rank: 1000, downloads: h.downloads, name, repo: h.repo, family: h.family, maker, engine: h.engine ?? '',
    kinds: ['Chat', ...(h.images ? ['Reads images'] : [])], params: h.params, active: h.active, bytes: about, about: true,
    fit: gibs === null || !total ? null : gibs <= total * 0.75 ? 'fits' : gibs <= total * 0.92 ? 'tight' : 'too_big', removed: h.refusals_removed,
  }
}

export function Get({ data, engine }: { data: Models; engine: string }) {
  const { overview } = useStore()
  const jobs = modelJobs(overview).map((j) => j.id + j.state).join()
  const makers = useGet<{ makers: { maker: string; models: SearchHit[] }[] }>('/models/makers')
  const popular = useGet<{ models: SearchHit[] }>('/models/popular')
  const pictures = useGet<PictureModels>('/images', jobs)
  const audio = useGet<AudioModels>('/audio', jobs)
  const [filter, setFilter] = useState<Filter>(NOTHING)
  const [group, setGroup] = useState<Group>('engine')
  const [search, setSearch] = useState<{ q: string; hits: SearchHit[] } | null>(null)
  const [searching, setSearching] = useState(false)
  const [error, setError] = useState('')
  const [direct, setDirect] = useState<string | null>(null)
  const [others, setOthers] = useState(false)
  const [terms, setTerms] = useState<{ model: Pick<CatalogModel, 'id' | 'name' | 'terms' | 'download'>; then?: () => Promise<void> } | null>(null)

  // An empty box brings back what is shown without a search.
  const change = (f: Filter) => { setFilter(f); if (!f.q) { setSearch(null); setDirect(null); setError('') } }
  const run = async () => {
    const q = filter.q.trim()
    if (!q || searching) return
    setError(''); setDirect(null)
    const repo = asRepo(q)
    if (repo) { setDirect(repo); setSearch(null); return }
    setSearching(true)
    try { setSearch({ q, hits: (await get<{ results: SearchHit[] }>('/models/search?source=huggingface&q=' + encodeURIComponent(q))).results }) }
    catch (x) { setError((x as Error).message); setSearch(null) }
    setSearching(false)
  }

  const total = data.recommended[0]?.estimate.total_gib ?? 0
  const known = data.recommended.map(catalog)
  const added = [...(pictures.data ? beside('images', pictures.data, total) : []), ...(audio.data ? beside('audio', audio.data, total) : [])]
  const hits = search ? search.hits : [...(makers.data?.makers.flatMap((m) => m.models) ?? []), ...(popular.data?.models ?? [])]
  // A repository that halOS has a card for isn't listed a second time, except when a search finds one that is
  // here: it may have other versions.
  const installed = (repo: string) => data.installed.some((m) => sameRepo(m.repo, repo))
  const fresh = [...new Map(hits.filter((h) => (search && installed(h.repo)) || !known.some((k) => sameRepo(k.repo, h.repo) && k.engine === h.engine)).map((h) => [h.repo, h])).values()].map((h) => found(h, total))
  const isHere = (x: Item) => x.from === 'hit' && installed(x.repo)
  const all = [...known, ...added, ...fresh]
  // The words of a search have been matched by Hugging Face already, in its own way.
  const list = all.filter((x) => matches(x, search && x.from === 'hit' ? { ...filter, q: '' } : filter, engine) && (!filter.fits || x.fit !== 'too_big' || isHere(x)))
  const offered = list.filter((x) => !isHere(x) && (x.engine || others))
  const have = list.filter(isHere)
  const unrunnable = list.filter((x) => !x.engine).length
  offered.sort((a, b) => a.rank - b.rank || b.downloads - a.downloads)

  const chat = [...(overview?.engines ?? [])].sort((a, b) => Number(!!a.experimental) - Number(!!b.experimental))
  const engines: [string, string][] = [...chat.map((e): [string, string] => [e.id, short(e.name)]), ...BESIDE.map(([id, name]): [string, string] => [id, name])]
  const about = (id: string) => BESIDE.find((b) => b[0] === id)?.[2] ?? (chat.find((e) => e.id === id)?.experimental ? 'Experimental.' : '')
  const rows: RowProps['all'] = { list: all, free: data.disk.room, here: data.installed, names: engines, terms: setTerms }
  const some = narrowed(filter, engine)
  const waiting = !search && (!makers.data && !makers.error || !popular.data && !popular.error)

  return (
    <>
      <FilterBar all={all} filter={filter} set={change} engine={engine} setEngine={(id) => go('/models/get' + (id ? '/' + id : ''))} engines={engines}
        label="Search models" placeholder="Search models, or paste a Hugging Face address" fits submit={{ busy: searching, run }} />
      {error && <p class="err" role="alert"><Links text={error} /></p>}
      {direct && <section class="pn c"><h2 class="mono" style={{ fontSize: '16px' }}>{direct}</h2><Repo key={direct} repo={direct} free={data.disk.room} here={data.installed} /></section>}
      <div class="r">
        <span class="mut grow" role="status">{some ? plain(offered.length, 'model') + (offered.length === 1 ? ' matches.' : ' match.') : 'Recommended first, then the most downloaded.'}</span>
        <GroupBy now={group} set={setGroup} />
      </div>
      {!search && (makers.error || popular.error) && <p class="mut"><Links text={makers.error || popular.error || ''} /></p>}
      <div class="stack" data-tour="models">
        {group === 'engine' ? [...engines, ['', 'No engine for these'] as [string, string]].map(([id, name]) => {
          const mine = offered.filter((x) => under(x, engine) === id)
          const kept = have.filter((x) => under(x, engine) === id)
          return (mine.length > 0 || kept.length > 0) && <Section key={id} name={name} about={about(id)} items={mine} kept={kept} first={some ? MANY : FIRST} rows={rows} />
        }) : <ByModel items={offered} rows={rows} />}
      </div>
      {!offered.length && !direct && !waiting && <section class="pn c"><p class="mut">{search ? 'Nothing found. Try a shorter name.' : 'No model matches. Take a filter away, or search for one by name.'}</p></section>}
      {waiting && <p class="mut r" role="status"><span class="spin" />Asking Hugging Face for more</p>}
      {unrunnable > 0 && <div class="r">
        <span class="mut grow">{plain(unrunnable, 'more model')} found that no engine on this machine seems to run.</span>
        <button type="button" class="b" aria-pressed={others} onClick={() => setOthers(!others)}>{others ? 'Hide them' : 'Show them'}</button>
      </div>}
      {terms && <Terms model={terms.model} then={terms.then} close={() => setTerms(null)} />}
      <WantToken />
      <Sources />
      <p class="mut sm">Speeds, memory and sizes marked “about” are estimates. halOS hasn’t tested what community makers publish. “Refusals removed” means the maker changed the model so that it no longer turns requests down, including harmful ones. A price per million tokens is what a model’s use is counted as. You don’t pay it.</p>
    </>
  )
}

interface RowProps {
  x: Item
  inFamily?: boolean
  all: { list: Item[]; free: number; here: InstalledModel[]; names: [string, string][]; terms: (t: { model: Pick<CatalogModel, 'id' | 'name' | 'terms' | 'download'>; then?: () => Promise<void> }) => void }
}
type Rows = RowProps['all']

const Head = () => <div class="mrow mhead" aria-hidden="true"><div>Model</div><div>Parameters</div><div>Download</div><div>On this machine</div><div /></div>

function Section({ name, about, items, kept, first, rows }: { name: string; about: string; items: Item[]; kept: Item[]; first: number; rows: Rows }) {
  const [all, setAll] = useState(false)
  const [mine, setMine] = useState(false)
  // Halogen's packages that make audio sort after its chat models, and would hide behind "Show all".
  const shown = all ? items : items.filter((x, i) => i < first || (x.from === 'catalog' && !!x.m.makes))
  return (
    <section class="pn c tight">
      <div class="r"><h2>{name}</h2><span class="mut sm grow">{about}</span><span class="mut sm">{plain(items.length, 'model')}</span></div>
      {shown.length > 0 && <div><Head />{shown.map((x) => <Row key={x.key} x={x} all={rows} />)}</div>}
      {(all ? items.length > first : items.length > shown.length) && <div><button type="button" class="b" onClick={() => setAll(!all)}>{all ? 'Show fewer' : `Show all ${items.length} for ${name}`}</button></div>}
      {kept.length > 0 && <>
        <div class="r"><span class="mut sm grow">{kept.length === 1 ? 'You already have one of these.' : `You already have ${kept.length} of these.`} <a href="#/models/installed">My models</a></span>
          <button type="button" class="b s" aria-expanded={mine} aria-label={(mine ? 'Hide' : 'Show') + ' what you have of ' + name} onClick={() => setMine(!mine)}>{mine ? 'Hide' : 'Show'}</button></div>
        {mine && <div>{kept.map((x) => <Row key={x.key} x={x} all={rows} />)}</div>}
      </>}
    </section>
  )
}

/** One row for each model, with its versions under it, whoever made them and whichever engine runs them. */
function ByModel({ items, rows }: { items: Item[]; rows: Rows }) {
  const [open, setOpen] = useState<string[]>([])
  const sets = new Map<string, Item[]>()
  for (const x of items) sets.set(x.family || x.name, [...(sets.get(x.family || x.name) ?? []), x])
  if (!items.length) return null
  return (
    <section class="pn c tight"><div><Head />{[...sets].map(([name, l]) => {
      const is = open.includes(name)
      const sizes = l.map((x) => x.bytes).filter((b): b is number => b !== null)
      const [low, high] = [Math.min(...sizes), Math.max(...sizes)]
      const best = l[0]
      return (
        <div key={name}>
          <div class="mrow">
            <div class="mwhat">
              <button type="button" class={'fold' + (is ? ' open' : '')} aria-expanded={is} aria-label={'Versions of ' + name} onClick={() => setOpen(is ? open.filter((n) => n !== name) : [...open, name])}><Arrow /></button>
              <div><div class="mname"><h3>{name}</h3>{[...new Set(l.flatMap(enginesOf))].map((id) => <Chip key={id}>{rows.names.find((n) => n[0] === id)?.[1] ?? 'No engine'}</Chip>)}</div></div>
            </div>
            <div><span class="mkey">Parameters</span><Params m={l.find((x) => x.params) ?? best} /></div>
            <div><span class="mkey">Download</span>{!sizes.length ? '–' : low === high ? gib(low / 1e9) : num(low / 1e9, 0) + ' to ' + gib(high / 1e9)}</div>
            <div><span class="mkey">On this machine</span><Chance fit={best.fit} /></div>
            <div class="mdo mut sm">{plain(l.length, 'version')}</div>
          </div>
          {is && <div class="mver">{l.map((x) => <Row key={x.key} x={x} all={rows} inFamily />)}</div>}
        </div>
      )
    })}</div></section>
  )
}

const Arrow = () => <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2.5" d="m9 5 7 7-7 7" /></svg>
const Chance = ({ fit }: { fit: Facts['fit'] }) => fit === null ? <span class="mut">–</span> : <Fit est={{ verdict: fit } as CatalogModel['estimate']} />

function Row({ x, inFamily, all }: RowProps) {
  const { overview } = useStore()
  const [open, setOpen] = useState(false)
  const called = (id: string) => all.names.find((n) => n[0] === id)?.[1]
  const engine = x.engine ? enginesOf(x).map(called).join(' or ') : ''
  // Where else it, or another version of it, runs.
  const elsewhere = [...enginesOf(x), ...all.list.filter((y) => x.family && y.family === x.family).flatMap(enginesOf)]
  const also = [...new Set(elsewhere.filter((id) => id && id !== x.engine).map(called))]
  const catalogued = x.from === 'catalog' ? x.m : null
  const here = catalogued && (all.here.find((i) => i.id === catalogued.id) ?? all.here.find((i) => i.repo === catalogued.repo && i.kind === 'main'))
  const hit = x.from === 'hit' ? x.h : null
  const mine = !!hit && all.here.some((m) => sameRepo(m.repo, x.repo))
  const job = hit && modelJobs(overview).find((j) => sameRepo(j.repo, x.repo) && UNFINISHED[j.state])
  const room = x.from === 'hit' || x.bytes === null || x.bytes < all.free
  const unfold = catalogued ? 'Details of ' + x.name : hit ? (open ? 'Close ' : mine ? 'Other versions of ' : 'See versions of ') + x.repo : ''
  const chips: ComponentChildren = <>
    {catalogued && <Chip kind="in2">{catalogued.best ? 'Best match' : 'Recommended'}</Chip>}
    <Tags tags={x.kinds.filter((k) => k !== 'Chat')} />
    {catalogued?.format === 'loom' && <Chip>Loom</Chip>}
    {x.removed && !catalogued && <Chip kind="er">Refusals removed</Chip>}
    {hit?.gated && <Chip kind="wa">Needs access</Chip>}
    {hit?.cant_run && <Chip kind="wa">May not run yet</Chip>}
  </>
  return (
    <div class="mitem">
      <div class="mrow">
        <div class="mwhat">
          {catalogued && <button type="button" class={'fold' + (open ? ' open' : '')} aria-expanded={open} aria-label={unfold} onClick={() => setOpen(!open)}><Arrow /></button>}
          <div>
            <div class="mname">{catalogued?.refusals_removed && here?.accepted && <RemovedMark accepted={here.accepted} />}<h3>{x.name}</h3>{chips}</div>
            <div class="mut sm">
              {inFamily && <>Runs on <b>{engine || 'no engine here'}</b>. </>}
              {x.maker && <>By {x.maker}. </>}
              {hit && <>{plain(hit.downloads, 'download')}. </>}
              {!inFamily && also.length > 0 && <>Also on {also.join(', ')}. </>}
              {catalogued && twins(catalogued, all.list.flatMap((y) => y.from === 'catalog' && y.engine === x.engine ? [y.m] : [])) && <span class="mono">{catalogued.repo} </span>}
              {(catalogued?.price ?? hit?.price) && <ModelPrice price={(catalogued?.price ?? hit?.price)!} />}
            </div>
          </div>
        </div>
        <div><span class="mkey">Parameters</span><Params m={x} /></div>
        <div><span class="mkey">Download</span><Size m={x} /></div>
        <div><span class="mkey">On this machine</span><Chance fit={x.fit} /></div>
        <div class="mdo r">
          {catalogued && <Known m={catalogued} here={here ?? null} room={room} terms={all.terms} />}
          {x.from === 'beside' && <Beside x={x} room={room} terms={all.terms} />}
          {hit && <>
            {job && <a class="b" href="#/models/downloads" aria-label={UNFINISHED[job.state] + ': see the download of ' + x.repo}>{UNFINISHED[job.state]}</a>}
            {!x.engine && <Chip>No engine for it</Chip>}
            <button type="button" class="b" aria-expanded={open} aria-label={unfold} onClick={() => setOpen(!open)}>{open ? 'Close' : mine ? 'Other versions' : 'See versions'}</button>
          </>}
        </div>
      </div>
      {catalogued?.refusals_removed && !here?.accepted && <RemovedBanner />}
      {open && hit && <Repo repo={x.repo} free={all.free} here={all.here} />}
      {open && catalogued && <div class="c tight mmore">
        <p class="mut" style={{ maxWidth: '76ch' }}>{catalogued.text}</p>
        <MemoryMap est={catalogued.estimate} height={22} />
        <div class="r sm" style={{ gap: '6px 28px' }}>
          <span><span class="mut">Memory in use</span> <b>{num(catalogued.estimate.used_gib)} of {gib(catalogued.estimate.total_gib)}</b></span>
          {catalogued.speed && <span><span class="mut">Writes at about</span> <b>{catalogued.speed}</b></span>}
        </div>
      </div>}
      {catalogued && catalogued.estimate.verdict !== 'fits' && <p class="sm">{catalogued.estimate.text}</p>}
      {x.from !== 'hit' && catalogued?.state !== 'installed' && catalogued?.state !== 'in_use' && !room && <p class="note wa">There is not enough room on the drive. {bytes(all.free)} is free. Delete a model you no longer use first.</p>}
    </div>
  )
}

/** The button of a model that halOS has a card for. */
function Known({ m, here, room, terms }: { m: CatalogModel; here: InstalledModel | null; room: boolean; terms: Rows['terms'] }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const fits = m.estimate.verdict !== 'too_big'
  if (m.state === 'in_use') return <Chip kind="ok">In use</Chip>
  if (m.state === 'downloading') return <a class="b" href="#/models/downloads">See the download</a>
  if (m.state === 'installed') {
    if (m.makes === '3D models') return <a class="b" href="#/chat/3d">Make a 3D model</a>
    return m.makes ? <a class="b" href="#/chat/sounds">Make {m.makes === 'Music' ? 'music' : 'sounds'}</a>
      : <Btn kind="p" busy="Starting" disabled={!fits} label={'Use ' + m.name} run={() => use(here ?? { ...m, accepted: null }, now)}>Use this model</Btn>
  }
  return <Btn kind={m.best ? 'p' : ''} busy="Starting" disabled={!room || !fits} label={'Download ' + m.name} run={async () => { if (m.terms) terms({ model: m }); else await wanted(m.name, m.refusals_removed && m.repo, { catalog: m.id }) }}>Download</Btn>
}

function Beside({ x, room, terms }: { x: Extract<Item, { from: 'beside' }>; room: boolean; terms: Rows['terms'] }) {
  const { m, kind } = x
  const start = async () => { await post(`/${kind}/${m.id}/download`); await refresh(); go('/models/downloads') }
  if (m.state === 'installed') {
    const [page, label] = kind === 'images' ? ['pictures', 'Make pictures'] : audioUse('makes' in m ? m.makes : 'Music')
    return <a class="b" href={'#/chat/' + page}>{label}</a>
  }
  if (m.state === 'downloading') return <a class="b" href="#/models/downloads">See the download</a>
  return <Btn busy="Starting" disabled={!room} label={'Download ' + m.name} run={async () => { if ('terms' in m && m.terms) terms({ model: m, then: start }); else await start() }}>Download</Btn>
}
