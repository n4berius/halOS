import { useId, useState } from 'preact/hooks'
import { api, del, get, post, type AudioModels, type CatalogModel, type InstalledModel, type Job, type Models, type PictureModels, type Overview, type RepoInfo, type SearchHit } from '../api'
import { use } from '../engine'
import { bytes, gib, num, plain, web } from '../format'
import { ModelPrice } from '../money'
import { activeJobs, ask, go, refresh, say, theEngine, useGet, useStore } from '../store'
import { Links, WantToken } from './huggingface'
import { FromShare } from './shares'
import { Terms } from './sounds'
import { WhenFields, seconds } from './updates'
import { Bar, Btn, Chip, Dialog, Fit, Form, MemoryMap, RemovedBanner, RemovedMark, Segments, Tabs, Wait, left, part } from '../ui'

const modelJobs = (o: Overview | null) => (o?.jobs ?? []).filter((j) => j.kind === 'model')
// Changes whenever a download or the engine moves on, so that the lists load again.
export const modelsWatch = (o: Overview | null) => modelJobs(o).map((j) => j.id + j.state).join() + theEngine(o)?.state + theEngine(o)?.model?.id

export async function download(body: { catalog: string } | { source: string; repo: string; files?: string[] }, show = true) {
  await post('/models/download', body)
  await refresh()
  if (show) go('/models/downloads')
}

/** Asks first about a model without refusals, each time. */
function wanted(name: string, removed: string | false, body: Parameters<typeof download>[0]) {
  if (!removed) return download(body)
  ask({ title: 'Download ' + name + '?', text: '', ok: 'Accept and download', removed, run: () => download(body) })
}

/** Which engine runs it. The name comes from the engine itself. */
function RunsOn({ engine }: { engine: string | null }) {
  const { overview } = useStore()
  const e = overview?.engines.find((x) => x.id === engine)
  return e ? <><Chip>Runs on {e.name}</Chip>{e.experimental && <Chip kind="wa">Experimental</Chip>}</> : null
}

/** Two versions can have the same name from their maker. Then the repository tells them apart. */
export const twins = (m: { id: string; name: string }, all: { id: string; name: string }[]) => all.some((x) => x.id !== m.id && x.name === m.name)

export function ModelsPage({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  const tab = ['recommended', 'installed', 'find', 'share', 'downloads'].includes(sub[0]) ? sub[0] : 'recommended'
  const { data, error, reload } = useGet<Models>('/models', modelsWatch(overview))
  const busy = activeJobs(overview).filter((j) => j.kind === 'model').length
  return (
    <>
      <Tabs base="/models" now={tab} label="Model sections" items={[['recommended', 'Recommended'], ['installed', 'Installed'], ['find', 'Find models'], ['share', 'SMB/NFS/USB'], ['downloads', <>Downloads{busy > 0 && <Chip kind="in2">{busy}</Chip>}</>]]} />
      {tab === 'downloads' ? <Downloads models={data} /> : tab === 'share' ? <FromShare data={data} reload={reload} /> : !data ? <Wait error={error} retry={reload} />
        : tab === 'find' ? <Find free={data.disk.room} here={data.installed} data={data} group={sub[1]} />
        : tab === 'recommended' ? <Recommended data={data} only={sub[1]} /> : <Installed data={data} reload={reload} />}
    </>
  )
}

/** Versions of the same model together, in the order of the first of each. What halOS can't place comes last. */
function byFamily<T extends { family: string }>(all: T[]): [string, T[]][] {
  const groups = new Map<string, T[]>()
  for (const m of all) groups.set(m.family, [...(groups.get(m.family) ?? []), m])
  return [...groups].sort((a, b) => Number(!a[0]) - Number(!b[0]))
}
const OTHER = 'Other models'

const installedOf = (m: CatalogModel, all: InstalledModel[]) => all.find((i) => i.id === m.id) ?? all.find((i) => i.repo === m.repo && i.kind === 'main')

function Recommended({ data, only }: { data: Models; only?: string }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const [terms, setTerms] = useState<CatalogModel | null>(null)
  // Somebody who came here from an engine sees what that engine runs.
  const engine = overview?.engines.find((e) => e.id === only)
  const list = engine ? data.recommended.filter((m) => m.engine === engine.id) : data.recommended
  // Also what was added from a search or a share, which isn't among the recommendations.
  const others = engine ? data.installed.filter((m) => m.engine === engine.id && m.kind === 'main' && !m.makes && !list.some((c) => installedOf(c, data.installed) === m)) : []
  return (
    <>
      {engine && <section class="pn">
        <div class="r"><h2 class="grow">Models for {engine.name}</h2><a class="b" href={'#/models/find/' + engine.id}>Popular models for it</a><a class="b" href="#/models/recommended">Show all models</a></div>
      </section>}
      {others.length > 0 && <section class="pn c"><h2>Already on this machine</h2><div class="rows">{others.map((m) => (
        <div key={m.id} class="r">
          <span class="named grow">{m.refusals_removed && <RemovedMark accepted={m.accepted} />}<b>{m.name}</b></span>
          {m.in_use ? <Chip kind="ok">In use</Chip> : <Btn label={'Use ' + m.name} busy="Starting" run={() => use(m, now)}>Use</Btn>}
        </div>
      ))}</div></section>}
      <p class="mut lead">Picked for the memory in this machine, best match first. Nothing downloads until you choose it.</p>
      <div class="cols" data-tour="models">{list.map((m) => {
        const here = installedOf(m, data.installed)
        const room = m.download < data.disk.room
        const fits = m.estimate.verdict !== 'too_big'
        return (
          <section key={m.id} class="pn c">
            <div class="r">
              <div class="r grow"><span class="named">{m.refusals_removed && here?.accepted && <RemovedMark accepted={here.accepted} />}<h2>{m.name}</h2></span>{m.best && <Chip kind="in2">Best match</Chip>}<Fit est={m.estimate} />{m.format === 'loom' && <Chip>Loom</Chip>}{m.makes && <a href="#/chat/sounds" class="sm">Use it under Chat, Music &amp; sounds</a>}<RunsOn engine={m.engine} /><Tags tags={m.tags} /></div>
              {m.state === 'in_use' ? <Chip kind="ok">In use</Chip>
                : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                  : m.state === 'installed' ? <Btn kind="p" busy="Starting" disabled={!fits} run={() => use(here ?? { ...m, accepted: null }, now)}>Use this model</Btn>
                    : <Btn kind={m.best ? 'p' : ''} busy="Starting" disabled={!room || !fits} label={'Download ' + m.name} run={async () => { if (m.terms) setTerms(m); else await wanted(m.name, m.refusals_removed && m.repo, { catalog: m.id }) }}>Download</Btn>}
            </div>
            {m.refusals_removed && !here?.accepted && <RemovedBanner />}
            <p class="mut" style={{ maxWidth: '76ch' }}>{m.text}{twins(m, data.recommended) && <> <span class="mono">{m.repo}</span></>}</p>
            <MemoryMap est={m.estimate} height={22} />
            <div class="r sm" style={{ gap: '6px 28px' }}>
              <span><span class="mut">Memory in use</span> <b>{num(m.estimate.used_gib)} of {gib(m.estimate.total_gib)}</b></span>
              {m.speed && <span><span class="mut">Writes at about</span> <b>{m.speed}</b></span>}
              <span><span class="mut">Download</span> <b>{bytes(m.download)}</b></span>
              {m.price && <ModelPrice price={m.price} />}
            </div>
            {m.estimate.verdict !== 'fits' && <p class="sm">{m.estimate.text}</p>}
            {m.state === 'available' && !room && <p class="note wa">There is not enough room on the drive. {bytes(data.disk.room)} is free. Delete a model you no longer use first.</p>}
          </section>
        )
      })}</div>
      {!list.length && <section class="pn"><p class="mut">halOS has no recommendation for this machine yet. You can look for a model yourself under Find models.</p></section>}
      {terms && <Terms model={terms} close={() => setTerms(null)} />}
      <WantToken />
      <p class="mut sm">Speeds and memory are estimates. The bar shows how each model would fill this machine's memory. A price per million tokens is what a model’s use is counted as. You don’t pay it.</p>
    </>
  )
}

type Sort = 'name' | 'size'
const total = (list: InstalledModel[]) => list.reduce((a, m) => a + m.size, 0)
/** Who made it, or where it came from. */
const maker = (m: InstalledModel) => m.source === 'local' ? 'Copied from a share' : m.repo.split('/')[0]

/** What a filter can ask for. Choices of one kind add up; each further kind narrows. */
type Facet = 'can' | 'engine' | 'size' | 'more'
const FACETS: [Facet, string][] = [['can', 'Can'], ['engine', 'Engine'], ['size', 'Size'], ['more', 'Also']]
const SIZES = ['Under 20 GB', '20 to 60 GB', 'Over 60 GB']
const sizeOf = (bytes: number) => SIZES[bytes < 20e9 ? 0 : bytes <= 60e9 ? 1 : 2]
/** Only what halOS knows: nothing is guessed from a name. */
const can = (m: InstalledModel) => m.kind === 'npu' ? ['NPU helper'] : m.makes ? [m.makes] : !m.engine ? [] : ['Chat', ...(m.tags.includes('Reads images') ? ['Images'] : []), ...(m.context && m.context >= 1_000_000 ? ['Long context'] : [])]

function Installed({ data, reload }: { data: Models; reload: () => void }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const d = data.disk
  const [updating, setUpdating] = useState<InstalledModel | null>(null)
  const [sort, setSort] = useState<Sort>('name')
  const [helpers, setHelpers] = useState(false)
  const [open, setOpen] = useState<string[]>([])
  const [text, setText] = useState('')
  const [filtering, setFiltering] = useState(false)
  const [picked, setPicked] = useState<Partial<Record<Facet, string[]>>>({})
  const path = (m: InstalledModel) => '/models/' + encodeURIComponent(m.id)
  const check = async () => {
    const { found } = await post<{ found: number }>('/models/check')
    reload()
    say(found ? plain(found, 'model') + ' with a newer version' : 'Every model is up to date')
  }
  // A tag has room for "Halogen", not for "Halogen Flash Server".
  const engineName = (m: InstalledModel) => overview?.engines.find((e) => e.id === m.engine)?.name.replace(/( Flash)? Server$/, '')
  const experimental = (m: InstalledModel) => !!overview?.engines.find((e) => e.id === m.engine)?.experimental
  const tags: Record<Facet, (m: InstalledModel) => string[]> = {
    can,
    engine: (m) => [engineName(m) ?? 'No engine'],
    size: (m) => [sizeOf(m.size)],
    more: (m) => [m.in_use && 'In use', m.update && 'Newer version', m.format === 'loom' && 'Loom', experimental(m) && 'Experimental', m.source === 'local' && 'From a share', m.refusals_removed && 'Refusals removed'].filter((x): x is string => !!x),
  }
  const words = text.trim().toLowerCase().split(/\s+/).filter(Boolean)
  const chosen = FACETS.reduce((a, [k]) => a + (picked[k]?.length ?? 0), 0)
  const narrowed = chosen > 0 || words.length > 0
  const shown = data.installed.filter((m) => words.every((w) => [m.name, m.repo, m.family].join(' ').toLowerCase().includes(w))
    && FACETS.every(([k]) => !picked[k]?.length || tags[k](m).some((t) => picked[k]!.includes(t))))
  const main = shown.filter((m) => m.kind === 'main')
  const npu = shown.filter((m) => m.kind === 'npu')
  const chat = main.filter((m) => m.engine && !m.makes)
  const audio = main.filter((m) => m.engine && m.makes)
  const stuck = main.filter((m) => !m.engine)
  const running = npu.filter((m) => m.in_use).length
  const bySort = (a: [string, InstalledModel[]], b: [string, InstalledModel[]]) => sort === 'size' ? total(b[1]) - total(a[1]) : a[0].localeCompare(b[0])
  // Versions of one model stand together. A model with no other version needs no heading.
  const sets = (list: InstalledModel[]) => [...byFamily(list)].flatMap(([family, l]): [string, InstalledModel[]][] => family && l.length > 1 ? [[family, l]] : l.map((m) => [m.name, [m]])).sort(bySort)
  const toggle = (id: string) => setOpen(open.includes(id) ? open.filter((x) => x !== id) : [...open, id])
  const pick = (k: Facet, v: string) => { const l = picked[k] ?? []; setPicked({ ...picked, [k]: l.includes(v) ? l.filter((x) => x !== v) : [...l, v] }) }
  const clear = () => { setText(''); setPicked({}) }

  const row = (m: InstalledModel) => {
    const is = open.includes(m.id)
    const can_ = can(m)
    return (
      <li key={m.id} class={'mr' + (m.in_use && m.kind === 'main' ? ' on' : '')}>
        <div class="mr-head" onClick={(e) => { if (!(e.target as Element).closest('button, a, .mark')) toggle(m.id) }}>
          <button type="button" class={'fold' + (is ? ' open' : '')} aria-expanded={is} aria-label={'Details of ' + m.name} onClick={() => toggle(m.id)}><svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2.5" d="m9 5 7 7-7 7" /></svg></button>
          <div class="mr-what">
            <span class="named">{m.refusals_removed && <RemovedMark accepted={m.accepted} />}<b>{m.name}</b></span>
            <span class="tagline">
              {m.kind === 'main' && m.engine && !m.makes && <Chip kind="in2">{engineName(m)}</Chip>}
              {experimental(m) && <Chip kind="wa">Experimental</Chip>}
              {can_.filter((t) => t !== 'Chat').map((t) => <Chip key={t}>{t}</Chip>)}
              {m.format === 'loom' && !m.makes && <Chip>Loom</Chip>}
              {m.update && !m.updating && <Chip kind="wa">Newer version</Chip>}
            </span>
            {m.price && <span class="mut sm"><ModelPrice price={m.price} /></span>}
          </div>
          <span class="mr-size">{bytes(m.size)}</span>
          <div class="r nw mr-do">
            {m.kind === 'npu' ? (m.in_use ? <Chip kind="ok">In use</Chip> : <a class="b" href="#/engines/halogen/hardware">Set up</a>)
              : m.makes ? <a class="b" href="#/chat/sounds">Make {m.makes === 'Music' ? 'music' : 'sounds'}</a>
                : m.in_use ? <Chip kind="ok">In use</Chip> : m.engine && <Btn label={'Use ' + m.name} busy="Starting" run={() => use(m, now)}>Use</Btn>}
          </div>
        </div>
        {m.refusals_removed && !m.accepted && <div class="mr-more"><RemovedBanner /></div>}
        {is && <div class="mr-more">
          <dl class="facts sm">
            <div><dt>Maker</dt><dd>{m.source === 'local' ? maker(m) : <span class="mono">{m.repo}</span>}</dd></div>
            {m.source !== 'local' && <div><dt>From</dt><dd>{m.source === 'openface' ? 'OpenFace' : 'Hugging Face'}</dd></div>}
            {m.context && <div><dt>Longest conversation</dt><dd>{num(m.context)} tokens</dd></div>}
            {!m.engine && <div><dt>Engine</dt><dd>No engine on this machine can run it.</dd></div>}
          </dl>
          {m.previous !== null && !m.updating && <div class="r sm"><span class="mut">The version before is still here ({bytes(m.previous)}).</span>
            <button type="button" class="b link" aria-label={'Go back to the earlier ' + m.name} onClick={() => ask({ title: 'Go back to the earlier version?', text: `The newer version of ${m.name} is deleted. You can download it again later.${m.in_use ? ' The engine restarts, so replies being written then stop.' : ''}`, ok: 'Go back', run: async () => { await post(path(m) + '/back'); reload(); await refresh() } })}>Go back</button>
            <button type="button" class="b link" aria-label={'Delete the earlier ' + m.name} onClick={() => ask({ title: 'Delete the earlier version?', text: `This frees ${bytes(m.previous ?? 0)}. You can’t go back to it then.`, ok: 'Delete', danger: true, run: async () => { await del(path(m) + '/previous'); reload() } })}>Delete it</button></div>}
          <div class="r">
            {m.updating ? <a class="b" href="#/models/downloads">See the download</a> : m.update && <button type="button" class="b p" aria-label={'Update ' + m.name} onClick={() => setUpdating(m)}>Update</button>}
            {!m.in_use && <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.size)}. You can ${m.source === 'local' ? 'copy' : 'download'} it again later.`, ok: 'Delete', danger: true, run: async () => { await del(path(m)); say(m.name + ' deleted'); reload() } })}>Delete</button>}
            {m.in_use && <span class="mut sm">It can’t be deleted while it is in use.</span>}
          </div>
        </div>}
      </li>
    )
  }
  const section = (title: string, list: InstalledModel[], note?: string) => list.length > 0 && (
    <section class="pn c tight">
      <div class="r"><h2>{title}</h2><span class="sp" /><span class="mut sm">{plain(list.length, 'model')}, {bytes(total(list))}</span></div>
      {note && <p class="mut sm">{note}</p>}
      {sets(list).map(([name, l]) => l.length === 1 ? <ul key={l[0].id} class="ml">{row(l[0])}</ul> : (
        <div key={name} class="fam">
          <div class="r"><h3>{name}</h3><span class="mut sm">{l.length} versions, {bytes(total(l))}</span></div>
          <ul class="ml">{[...l].sort((a, b) => Number(b.in_use) - Number(a.in_use) || (sort === 'size' ? b.size - a.size : a.name.localeCompare(b.name))).map(row)}</ul>
        </div>
      ))}
    </section>
  )
  // A few models can be taken in at a glance, without tools for finding one.
  const many = data.installed.length > 3
  return (
    <>
      <section class="pn c">
        <div class="r"><h2>Room for models</h2><span class="sp" /><span class="mut">{bytes(d.free)} free of {bytes(d.total)}</span></div>
        <Segments height={12} parts={[{ name: 'Models', size: d.models, text: bytes(d.models), color: 'var(--s1)' }, { name: 'Everything else', size: d.total - d.free - d.models, text: bytes(Math.max(0, d.total - d.free - d.models)), color: 'var(--s2)' }, { name: 'Free', size: d.free, text: bytes(d.free) }]} legend="small" />
        {!data.installed.length && <><p class="mut">No models here yet.</p><a class="b p" href="#/models/recommended">Choose a model</a></>}
      </section>
      {many && <section class="pn c tight" role="search">
        <div class="r">
          <input type="search" class="in grow" placeholder="Search by name or maker" aria-label="Search installed models" value={text} onInput={(e) => setText(e.currentTarget.value)} />
          <button type="button" class="b" aria-expanded={filtering} onClick={() => setFiltering(!filtering)}>Filter{chosen > 0 && <Chip kind="in2">{chosen}</Chip>}</button>
          <div class="seg" role="group" aria-label="Sort by">{([['name', 'Name'], ['size', 'Largest']] as const).map(([k, label]) => <button key={k} type="button" aria-pressed={sort === k} onClick={() => setSort(k)}>{label}</button>)}</div>
        </div>
        {filtering && FACETS.map(([k, label]) => {
          const all = [...new Set(data.installed.flatMap(tags[k]))].sort((a, b) => k === 'size' ? SIZES.indexOf(a) - SIZES.indexOf(b) : a.localeCompare(b))
          return all.length > 0 && <div key={k} class="r facet" role="group" aria-label={label}><span class="mut sm">{label}</span>
            {all.map((v) => <button key={v} type="button" class="pill" aria-pressed={!!picked[k]?.includes(v)} onClick={() => pick(k, v)}>{v}</button>)}</div>
        })}
        {narrowed && <div class="r sm"><span class="mut" role="status">{shown.length} of {plain(data.installed.length, 'model')}</span><button type="button" class="b link" onClick={clear}>Show all</button></div>}
      </section>}
      {section('Chat models', chat)}
      {section('Music and sound effects', audio, 'These run beside your chat model.')}
      {npu.length > 0 && <section class="pn c tight">
        <div class="r"><h2>NPU helpers</h2><span class="mut sm grow">{running} in use, {npu.length} installed, {bytes(total(npu))}</span>
          {!narrowed && <button type="button" class="b" aria-expanded={helpers} onClick={() => setHelpers(!helpers)}>{helpers ? 'Hide' : 'Show'}</button>}</div>
        {(helpers || narrowed) && <ul class="ml">{npu.map(row)}</ul>}
      </section>}
      {section('No engine can run these', stuck)}
      {narrowed && !shown.length && <section class="pn c"><p class="mut">No installed model matches.</p><button type="button" class="b" onClick={clear}>Show all</button></section>}
      {data.installed.length > 0 && <div class="r"><p class="mut sm grow">halOS looks for newer versions twice a day. Nothing updates by itself.</p><Btn busy="Checking" run={check}>Check for newer versions</Btn></div>}
      {updating?.update && <UpdateModel m={updating} free={d.free} close={() => setUpdating(null)} />}
    </>
  )
}

function UpdateModel({ m, free, close }: { m: InstalledModel; free: number; close: () => void }) {
  const { overview } = useStore()
  const [at, setAt] = useState<string | null>(null)
  const runs = m.in_use && ['running', 'starting'].includes(theEngine(overview)?.state ?? '')
  const { download, changes, failed } = m.update!
  const run = async () => {
    await post(`/models/${encodeURIComponent(m.id)}/update`, runs && at ? { at: seconds(at) } : {})
    close()
    await refresh()
    go('/models/downloads')
  }
  return (
    <Dialog title={'Update ' + m.name} close={close}>
      <p class="mut">Its maker published a newer version. {download ? `${bytes(download)} to download. ` : ''}You can keep using the one you have until the new one is complete, and go back to it afterwards. {web(changes) && <a href={web(changes)} target="_blank" rel="noreferrer">See the changes</a>}</p>
      {failed && <p class="note wa">This version didn’t start on this machine, so halOS went back to the one before. It will likely fail again until the engine or the model changes. {failed}</p>}
      {download > free ? <><p class="note wa">There is not enough room on the drive. {bytes(free)} is free. Delete a model you no longer use first.</p><div class="r"><button type="button" class="b" onClick={close}>Close</button></div></> : (
        <Form ok={!runs ? 'Download' : at ? 'Download and restart later' : 'Download and restart'} busy="Starting" run={run} onCancel={close}>
          {runs && <><p>The engine restarts to use it, so replies being written then stop.</p><WhenFields now="Restart as soon as it is downloaded" at={at} set={setAt} /></>}
        </Form>
      )}
    </Dialog>
  )
}

const JOB: Record<Job['state'], [string, 'ok' | 'wa' | 'er' | 'in2' | '']> = { running: ['Downloading', 'in2'], paused: ['Paused', 'wa'], done: ['Finished', 'ok'], failed: ['Did not finish', 'er'], cancelled: ['Cancelled', ''] }

function Downloads({ models }: { models: Models | null }) {
  const { overview } = useStore()
  const jobs = overview?.jobs ?? []
  const act = (j: Job, what: string) => async () => { await post(`/jobs/${encodeURIComponent(j.id)}/${what}`); await refresh() }
  if (!jobs.length) return <section class="pn c"><h2>No downloads yet</h2><p class="mut">Pick a model and its progress shows here.</p><a class="b p" href="#/models/recommended">See recommended models</a></section>
  return (
    <>{jobs.map((j) => {
      const live = j.state === 'running' || j.state === 'paused'
      const m = j.state === 'done' && j.model ? models?.installed.find((x) => x.id === j.model) : undefined
      const p = part(j)
      return (
        <section key={j.id} class="pn c">
          <div class="r"><div class="r grow"><h2>{j.title}</h2><Chip kind={JOB[j.state][1]}>{j.copy && j.state === 'running' ? 'Copying' : JOB[j.state][0]}</Chip></div>
            {j.kind === 'model' && j.state === 'running' && <Btn busy="Pausing" run={act(j, 'pause')}>Pause</Btn>}
            {j.kind === 'model' && (j.state === 'paused' || j.state === 'failed') && <Btn kind="p" busy="Resuming" run={act(j, 'resume')}>{j.state === 'failed' ? 'Try again' : 'Resume'}</Btn>}
            {j.kind === 'model' && live && <button type="button" class="b d" onClick={() => ask({ title: j.copy ? 'Stop copying?' : 'Cancel this download?', text: j.sends ? 'The part that is already copied there is deleted.' : 'The part that is already here is deleted.', ok: j.copy ? 'Stop copying' : 'Cancel the download', danger: true, run: act(j, 'cancel') })}>Stop and delete</button>}
            {m?.kind === 'main' && m.engine && (m.in_use ? <Chip kind="ok">In use</Chip> : <Btn kind="p" busy="Starting" run={() => use(m, theEngine(overview))}>Use this model</Btn>)}
            {m?.kind === 'npu' && <a class="b p" href="#/engines/halogen/hardware">Set up</a>}
            {!live && <Btn run={async () => { await api('DELETE', '/jobs/' + encodeURIComponent(j.id)); await refresh() }}>Clear</Btn>}
          </div>
          {live && <>
            <Bar part={p} label={j.title} />
            <div class="r mut sm" style={{ gap: '4px 22px' }}>
              <span>{bytes(j.done)}{j.total ? ' of ' + bytes(j.total) : ''}{p !== null && ` (${Math.floor(p * 100)}%)`}</span>
              {j.state === 'running' && j.rate > 0 && <span>{bytes(j.rate)} a second</span>}
              {left(j) && <span>{left(j)}</span>}
              {j.message && <span>{j.message}</span>}
            </div>
          </>}
          {j.state === 'failed' && <p class="err"><Links text={j.message || 'The download stopped. Try again to go on from where it was.'} /></p>}
        </section>
      )
    })}</>
  )
}

// ---- Find models on Hugging Face ----
// Accepts "owner/name" and a pasted page address.
const asRepo = (q: string) => q.trim().replace(/^https?:\/\/(www\.)?huggingface\.co\//, '').split(/[?#]/)[0].match(/^([\w.-]+\/[\w.-]+)(\/(tree|blob|resolve)\/.*)?\/?$/)?.[1] ?? null

interface Finding { free: number; here: InstalledModel[] }
function Find({ free, here, data, group }: Finding & { data: Models; group?: string }) {
  const [q, setQ] = useState('')
  const [hits, setHits] = useState<SearchHit[] | null>(null)
  const [searching, setSearching] = useState(false)
  const [error, setError] = useState('')
  const [direct, setDirect] = useState<string | null>(null)
  // An empty box brings the community makers back.
  const type = (text: string) => { setQ(text); if (!text) { setHits(null); setDirect(null); setError('') } }
  const search = async (e: Event) => {
    e.preventDefault()
    const text = q.trim()
    if (!text || searching) return
    setSearching(true); setError(''); setDirect(null)
    try {
      const repo = asRepo(text)
      if (repo) { setDirect(repo); setHits(null) }
      else setHits((await get<{ results: SearchHit[] }>('/models/search?source=huggingface&q=' + encodeURIComponent(text))).results)
    } catch (x) { setError((x as Error).message); setHits(null) }
    setSearching(false)
  }
  return (
    <>
      <p class="mut lead">Search Hugging Face, the largest collection of open models. You see the ones an engine on this machine can run, and not those you already have.</p>
      <form class="r" onSubmit={search}>
        <input class="in grow" style={{ width: 'auto' }} type="search" aria-label="Search models" placeholder="Search by name, or paste owner/name" value={q} onInput={(e) => type(e.currentTarget.value)} />
        <button class="b p" disabled={searching || !q.trim()}>{searching && <span class="spin" />}{searching ? 'Searching' : 'Search'}</button>
      </form>
      {error && <p class="err" role="alert"><Links text={error} /></p>}
      {direct && <section class="pn c"><h2 class="mono" style={{ fontSize: '16px' }}>{direct}</h2><Repo key={direct} repo={direct} free={free} here={here} /></section>}
      {hits && (hits.length ? <Hits hits={hits} free={free} here={here} /> : <section class="pn"><p class="mut">Nothing found. Try a shorter name.</p></section>)}
      {!hits && !direct && <Popular free={free} here={here} data={data} group={group} />}
      <WantToken />
    </>
  )
}

export const Tags = ({ tags }: { tags: string[] }) => <>{tags.map((t) => <Chip key={t} kind={t === 'Refusals removed' ? 'er' : ''}>{t}</Chip>)}</>

const sameRepo = (a: string | null | undefined, b: string) => a?.toLowerCase() === b.toLowerCase()

/** What an engine here runs. The rest waits behind a button. */
function Hits({ hits, free, here }: { hits: SearchHit[] } & Finding) {
  const [all, setAll] = useState(false)
  const run = hits.filter((h) => h.runs)
  const rest = hits.length - run.length
  const shown = all ? [...run, ...hits.filter((h) => !h.runs)] : run
  return (
    <>
      <Families hits={shown} free={free} here={here} open />
      {rest > 0 && <div class="r">
        <span class="mut grow">{run.length ? `${plain(rest, 'more model')} found that no engine on this machine seems to run.` : 'No engine on this machine seems to run any of the models found.'}</span>
        <button type="button" class="b" aria-pressed={all} onClick={() => setAll(!all)}>{all ? 'Hide them' : 'Show them'}</button>
      </div>}
    </>
  )
}

const Families = ({ hits, open, ...rest }: { hits: SearchHit[]; open?: boolean } & Finding) =>
  !hits.length ? null : <div class="pn families">{byFamily(hits).map(([family, list], _, all) => <Family key={family} name={family || (all.length > 1 ? OTHER : 'Models')} hits={list} open={open || all.length === 1} {...rest} />)}</div>

const FIRST = 5

/** Every version of one model: folds away, starts with a few, and scrolls by itself once all are shown. */
function Family({ name, hits, free, here, open: first }: { name: string; hits: SearchHit[]; open: boolean } & Finding) {
  const [open, setOpen] = useState(first)
  const [all, setAll] = useState(false)
  const [mine, setMine] = useState(false)
  const id = useId()
  const have = hits.filter((h) => here.some((m) => sameRepo(m.repo, h.repo)))
  const fresh = hits.filter((h) => !have.includes(h))
  const more = fresh.length - FIRST
  return (
    <section>
      <h3><button type="button" class="fold" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}><span aria-hidden="true">{open ? '▾' : '▸'}</span><span class="fill">{name}</span>
        <span class="mut sm">{fresh.length > 0 && plain(fresh.length, 'model')}{fresh.length > 0 && have.length > 0 && ', '}{have.length > 0 && have.length + ' installed'}</span></button></h3>
      <div id={id} hidden={!open}>
        {fresh.length > 0 && <div class={'rows' + (all ? ' scroll' : '')} {...(all && { tabIndex: 0, role: 'region', 'aria-label': 'Versions of ' + name })}><HitRows hits={all ? fresh : fresh.slice(0, FIRST)} free={free} here={here} /></div>}
        {more > 0 && <button type="button" class="b" style={{ marginTop: '14px' }} onClick={() => setAll(!all)}>{all ? 'Show fewer' : 'Show ' + more + ' more'}</button>}
        {have.length > 0 && <div class="c" style={{ marginTop: fresh.length ? '14px' : 0 }}>
          <div class="r"><span class="mut sm grow">{have.length === 1 ? 'You already have one of these.' : `You already have ${have.length} of these.`} <a href="#/models/installed">Installed</a></span>
            <button type="button" class="b s" aria-expanded={mine} aria-label={(mine ? 'Hide' : 'Show') + ' what you have of ' + name} onClick={() => setMine(!mine)}>{mine ? 'Hide' : 'Show'}</button></div>
          {mine && <div class="rows"><HitRows hits={have} free={free} here={here} /></div>}
        </div>}
      </div>
    </section>
  )
}

const UNFINISHED: Partial<Record<Job['state'], string>> = { running: 'Downloading', paused: 'Paused', failed: 'Did not finish' }

function HitRows({ hits, free, here }: { hits: SearchHit[] } & Finding) {
  const { overview } = useStore()
  const [open, setOpen] = useState<string | null>(null)
  return (
    <>{hits.map((h, i) => {
      const [maker, name] = h.repo.split('/')
      const job = modelJobs(overview).find((j) => sameRepo(j.repo, h.repo) && UNFINISHED[j.state])
      const mine = here.some((m) => sameRepo(m.repo, h.repo))
      return (
        <div key={h.repo} class="c" style={i ? undefined : { borderTop: 0 }}>
          <div class="r">
            <div class="grow"><b style={{ overflowWrap: 'anywhere' }}>{name}</b><div class="mut sm">by {maker}, {plain(h.downloads, 'download')}{h.updated && ', updated ' + day(h.updated)}</div>{h.price && <div class="mut sm"><ModelPrice price={h.price} /></div>}</div>
            {h.refusals_removed && <Chip kind="er">Refusals removed</Chip>}
            {h.gated && <Chip kind="wa">Needs access</Chip>}
            {h.runs ? <RunsOn engine={h.engine} /> : <Chip>No engine for it</Chip>}
            {job && <a class="b" href="#/models/downloads" aria-label={UNFINISHED[job.state] + ': see the download of ' + h.repo}>{UNFINISHED[job.state]}</a>}
            <button type="button" class="b" aria-expanded={open === h.repo} aria-label={(open === h.repo ? 'Close ' : mine ? 'Other versions of ' : 'See versions of ') + h.repo} onClick={() => setOpen(open === h.repo ? null : h.repo)}>{open === h.repo ? 'Close' : mine ? 'Other versions' : 'See versions'}</button>
          </div>
          {open === h.repo && <Repo repo={h.repo} free={free} here={here} />}
        </div>
      )
    })}</>
  )
}

/** Good choices without knowing a name, for each engine and for what runs beside them. */
function Popular({ free, here, data, group }: Finding & { data: Models; group?: string }) {
  const { overview } = useStore()
  const engines = [...(overview?.engines ?? [])].sort((a, b) => Number(!!a.experimental) - Number(!!b.experimental))
  const groups: [string, string][] = [...engines.map((e): [string, string] => [e.id, e.name]), ['pictures', 'Pictures'], ['sounds', 'Music & sounds']]
  const now = groups.some(([id]) => id === group) ? group! : 'halogen'
  const engine = engines.find((e) => e.id === now)
  return (
    <>
      <div class="c">
        <h2>Popular, by engine</h2>
        <div class="r" role="group" aria-label="Popular models for">{groups.map(([id, name]) => <button key={id} type="button" class="pill" aria-pressed={now === id} onClick={() => go('/models/find/' + id)}>{name}</button>)}</div>
      </div>
      {now === 'halogen' ? <Makers free={free} here={here} />
        : now === 'llama' ? <Llama free={free} here={here} />
        : now === 'pictures' ? <Beside kind="images" />
        : now === 'sounds' ? <Beside kind="audio" />
        : engine && <Only engine={engine} data={data} />}
    </>
  )
}

function Llama({ free, here }: Finding) {
  const { data, error } = useGet<{ models: SearchHit[] }>('/models/popular')
  if (error) return <p class="mut"><Links text={error} /></p>
  if (!data) return <p class="mut r" role="status"><span class="spin" />Asking Hugging Face</p>
  const hits = data.models.filter((h) => !here.some((m) => sameRepo(m.repo, h.repo)))
  return (
    <>
      <p class="mut lead">The most downloaded chat models from ggml-org, the team behind llama.cpp, that should fit this machine. Those under <a href="#/models/recommended">Recommended</a> aren’t repeated.</p>
      <section class="pn c">{hits.length ? <div class="rows"><HitRows hits={hits} free={free} here={here} /></div> : <p class="mut">Nothing more to show. Search above for any other model.</p>}</section>
    </>
  )
}

interface Offer { id: string; name: string; about: string; download: number; downloading: boolean; disabled?: boolean; tags: string[]; price?: CatalogModel['price']; get: () => Promise<void> }

/** The models of something that runs only its own. What is here already is left out. */
function Offers({ lead, offers, all }: { lead: string; offers: Offer[]; all: string }) {
  return (
    <>
      <p class="mut lead">{lead}</p>
      <section class="pn c">{!offers.length ? <p class="mut">{all} <a href="#/models/installed">Installed</a></p> : <div class="rows">{offers.map((m) => (
        <div key={m.id} class="c">
          <div class="r">
            <div class="r grow"><b>{m.name}</b><Tags tags={m.tags} /></div>
            {m.downloading ? <a class="b" href="#/models/downloads">See the download</a>
              : <Btn busy="Starting" disabled={m.disabled} label={'Download ' + m.name} run={m.get}>Download {bytes(m.download)}</Btn>}
          </div>
          <p class="mut sm">{m.about}</p>
          {m.price && <p class="mut sm"><ModelPrice price={m.price} /></p>}
        </div>
      ))}</div>}</section>
    </>
  )
}

/** An engine that runs a fixed set of models, such as Tessera. */
function Only({ engine, data }: { engine: { id: string; name: string; experimental?: boolean }; data: Models }) {
  const [terms, setTerms] = useState<CatalogModel | null>(null)
  const offers = data.recommended.filter((m) => m.engine === engine.id && (m.state === 'available' || m.state === 'downloading')).map((m): Offer => ({
    id: m.id, name: m.name, about: m.text, download: m.download, downloading: m.state === 'downloading', tags: m.tags, price: m.price,
    disabled: m.download >= data.disk.room || m.estimate.verdict === 'too_big',
    get: async () => { if (m.terms) setTerms(m); else await wanted(m.name, m.refusals_removed && m.repo, { catalog: m.id }) },
  }))
  return (
    <>
      <Offers offers={offers} all={`You have every model that halOS offers for ${engine.name}.`} lead={`${engine.name} runs the models halOS knows for it.${engine.experimental ? ' It is experimental.' : ''}`} />
      {terms && <Terms model={terms} close={() => setTerms(null)} />}
    </>
  )
}

/** Pictures and audio are made beside the chat model, each by its own program. */
function Beside({ kind }: { kind: 'images' | 'audio' }) {
  const { overview } = useStore()
  const jobs = modelJobs(overview).map((j) => j.id + j.state).join()
  const { data, error, reload } = useGet<PictureModels | AudioModels>('/' + kind, jobs)
  const [terms, setTerms] = useState<{ id: string; name: string; terms: string | null; download: number } | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  const start = async (id: string) => { await post(`/${kind}/${id}/download`); await refresh(); go('/models/downloads') }
  const offers = data.models.filter((m) => m.state !== 'installed').map((m): Offer => ({
    id: m.id, name: m.name, about: m.about, download: m.download, downloading: m.state === 'downloading',
    tags: 'makes' in m ? [m.makes] : m.changes ? ['Pictures', 'Changes pictures'] : ['Pictures'],
    get: async () => { if ('terms' in m && m.terms) setTerms(m); else await start(m.id) },
  }))
  const lead = (kind === 'images' ? 'These make pictures under Chat, beside your chat model. stable-diffusion.cpp runs them.' : 'These make music and sound effects under Chat, beside your chat model. audio.cpp runs them.')
    + (data.engine_download > 0 ? ` The first download also brings that program, ${bytes(data.engine_download)}.` : '')
  return (
    <>
      <Offers offers={offers} lead={lead} all="You have all of these already." />
      {terms && <Terms model={terms} close={() => setTerms(null)} then={() => start(terms.id)} />}
    </>
  )
}

function Makers({ free, here }: Finding) {
  const { data, error } = useGet<{ makers: { maker: string; models: SearchHit[] }[] }>('/models/makers')
  if (error) return <p class="mut"><Links text={error} /></p>
  const makers = data?.makers.filter((m) => m.models.length) ?? []
  if (!makers.length) return data ? <section class="pn"><p class="mut">The models halOS picked for Halogen are under <a href="#/models/recommended">Recommended</a>. Search above for any other.</p></section> : null
  const hits = makers.flatMap((m) => m.models).sort((a, b) => b.downloads - a.downloads)
  return (
    <>
      <div><h2>From community makers</h2><p class="mut lead">Models for Halogen by {makers.map((m) => m.maker).join(' and ')}, sorted by the model they are a version of. halOS hasn’t tested them. “Refusals removed” means the maker changed the model so that it no longer turns requests down, including harmful ones.</p></div>
      <Families hits={hits} free={free} here={here} />
    </>
  )
}
const day = (s: string) => { const d = new Date(s); return isNaN(+d) ? s : d.toLocaleDateString('en-US', { day: 'numeric', month: 'short', year: 'numeric' }) }

function Repo({ repo, free, here }: { repo: string } & Finding) {
  const { data, error, reload } = useGet<RepoInfo>('/models/repo?source=huggingface&repo=' + encodeURIComponent(repo), here.filter((m) => sameRepo(m.repo, repo)).length)
  const [picked, setPick] = useState<number | null>(null)
  if (error) return <div class="c"><p class="err" role="alert"><Links text={error} /></p><Btn run={reload}>Try again</Btn></div>
  if (!data) return <p class="mut r" role="status"><span class="spin" />Reading the file list</p>
  // The first that isn't here yet, until somebody picks another.
  const next = data.variants.findIndex((x) => !x.here)
  const pick = picked !== null && !data.variants[picked]?.here ? picked : next
  const v = data.variants[pick]
  return (
    <div class="c box">
      {data.refusals_removed && <RemovedBanner />}
      {data.note && <p>{data.note}</p>}
      {!v && data.variants.length ? <p>{data.variants.length > 1 ? 'You already have every version of this model.' : 'You already have this model.'} <a href="#/models/installed">Installed</a></p> : !v ? <p class="mut">{data.engine ? 'There is nothing to download here.' : 'No engine on this machine can run this model.'} It holds {plain(data.files.length, 'file')}, {bytes(data.size)} in total.</p> : <>
        <fieldset style={{ border: 0, padding: 0, margin: 0 }}><legend style={{ fontWeight: 600, padding: '0 0 8px' }}>{data.variants.length > 1 ? 'Choose a version. Smaller ones use less memory and are a little less exact.' : 'Version'}</legend>
          {data.variants.map((x, i) => <label key={x.name} class="radio"><input type="radio" name={'v-' + repo} checked={pick === i} disabled={x.here} onChange={() => setPick(i)} /><span class="fill">{x.name}{x.here && <> <Chip kind="ok">Installed</Chip></>}</span><span class="mut sm">{plain(x.files.length, 'file')}</span><b>{bytes(x.size)}</b></label>)}
        </fieldset>
        {v.size > free ? <p class="note wa">There is not enough room on the drive. {bytes(free)} is free.</p>
          : <Btn kind="p" busy="Starting" run={async () => wanted(data.repo.split('/')[1], data.refusals_removed && data.repo, { source: 'huggingface', repo: data.repo, files: v.files })}>Download {bytes(v.size)}</Btn>}
      </>}
    </div>
  )
}
