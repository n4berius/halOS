import { useId, useState } from 'preact/hooks'
import { api, del, get, post, type CatalogModel, type InstalledModel, type Job, type Models, type Overview, type RepoInfo, type SearchHit } from '../api'
import { use } from '../engine'
import { bytes, date, gib, num, plain } from '../format'
import { activeJobs, ask, go, refresh, say, theEngine, useGet, useStore } from '../store'
import { Links, WantToken } from './huggingface'
import { FromShare } from './shares'
import { Terms } from './sounds'
import { WhenFields, seconds } from './updates'
import { Bar, Btn, Chip, Dialog, Fit, Form, MemoryMap, RemovedBanner, Segments, Tabs, Wait, left, part } from '../ui'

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
  return e ? <Chip>Runs on {e.name}</Chip> : null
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
      <Tabs base="/models" now={tab} label="Model sections" items={[['recommended', 'Recommended'], ['installed', 'On this machine'], ['find', 'Find models'], ['share', 'From a share'], ['downloads', <>Downloads{busy > 0 && <Chip kind="in2">{busy}</Chip>}</>]]} />
      {tab === 'downloads' ? <Downloads models={data} /> : tab === 'share' ? <FromShare free={data?.disk.free ?? Infinity} /> : tab === 'find' ? <Find free={data?.disk.free ?? Infinity} /> : !data ? <Wait error={error} retry={reload} />
        : tab === 'recommended' ? <Recommended data={data} /> : <Installed data={data} reload={reload} />}
    </>
  )
}

const installedOf = (m: CatalogModel, all: InstalledModel[]) => all.find((i) => i.id === m.id) ?? all.find((i) => i.repo === m.repo && i.kind === 'main')

function Recommended({ data }: { data: Models }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const [terms, setTerms] = useState<CatalogModel | null>(null)
  return (
    <>
      <p class="mut lead">Picked for the memory in this machine, best match first. Nothing downloads until you choose it.</p>
      <div class="cols">{data.recommended.map((m) => {
        const here = installedOf(m, data.installed)
        const room = m.download < data.disk.free
        const fits = m.estimate.verdict !== 'too_big'
        return (
          <section key={m.id} class="pn c">
            <div class="r">
              <div class="r grow"><h2>{m.name}</h2>{m.best && <Chip kind="in2">Best match</Chip>}<Fit est={m.estimate} />{m.format === 'loom' && <Chip>Loom</Chip>}{m.makes && <a href="#/sounds" class="sm">Use it under Music &amp; sounds</a>}<RunsOn engine={m.engine} /><Tags tags={m.tags} /></div>
              {m.state === 'in_use' ? <Chip kind="ok">In use</Chip>
                : m.state === 'downloading' ? <a class="b" href="#/models/downloads">See the download</a>
                  : m.state === 'installed' ? <Btn kind="p" busy="Starting" disabled={!fits} run={() => use(here ?? { ...m, accepted: null }, now)}>Use this model</Btn>
                    : <Btn kind={m.best ? 'p' : ''} busy="Starting" disabled={!room || !fits} label={'Download ' + m.name} run={async () => { if (m.terms) setTerms(m); else await wanted(m.name, m.refusals_removed && m.repo, { catalog: m.id }) }}>Download</Btn>}
            </div>
            {m.refusals_removed && <RemovedBanner />}
            <p class="mut" style={{ maxWidth: '76ch' }}>{m.text}{twins(m, data.recommended) && <> <span class="mono">{m.repo}</span></>}</p>
            <MemoryMap est={m.estimate} height={22} />
            <div class="r sm" style={{ gap: '6px 28px' }}>
              <span><span class="mut">Memory in use</span> <b>{num(m.estimate.used_gib)} of {gib(m.estimate.total_gib)}</b></span>
              {m.speed && <span><span class="mut">Writes at about</span> <b>{m.speed}</b></span>}
              <span><span class="mut">Download</span> <b>{bytes(m.download)}</b></span>
            </div>
            {m.estimate.verdict !== 'fits' && <p class="sm">{m.estimate.text}</p>}
            {m.state === 'available' && !room && <p class="note wa">There is not enough room on the drive. {bytes(data.disk.free)} is free. Delete a model you no longer use first.</p>}
          </section>
        )
      })}</div>
      {!data.recommended.length && <section class="pn"><p class="mut">halOS has no recommendation for this machine yet. You can look for a model yourself under Find models.</p></section>}
      {terms && <Terms model={terms} close={() => setTerms(null)} />}
      <WantToken />
      <p class="mut sm">Speeds and memory are estimates. The bar shows how each model would fill this machine's memory.</p>
    </>
  )
}

function Installed({ data, reload }: { data: Models; reload: () => void }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const d = data.disk
  const [updating, setUpdating] = useState<InstalledModel | null>(null)
  const path = (m: InstalledModel) => '/models/' + encodeURIComponent(m.id)
  const check = async () => {
    const { found } = await post<{ found: number }>('/models/check')
    reload()
    say(found ? plain(found, 'model') + ' with a newer version' : 'Every model is up to date')
  }
  return (
    <section class="pn c">
      <div class="r"><h2>Room for models</h2><span class="sp" /><span class="mut">{bytes(d.free)} free of {bytes(d.total)}</span></div>
      <Segments height={12} parts={[{ name: 'Models', size: d.models, text: bytes(d.models), color: 'var(--s1)' }, { name: 'Everything else', size: d.total - d.free - d.models, text: bytes(Math.max(0, d.total - d.free - d.models)), color: 'var(--s2)' }, { name: 'Free', size: d.free, text: bytes(d.free) }]} legend="small" />
      {!data.installed.length ? <><p class="mut">No models here yet.</p><a class="b p" href="#/models/recommended">Choose a model</a></> : (
        <div class="tw"><table class="t cards">
          <thead><tr><th scope="col" style={{ width: '42%' }}>Model</th><th scope="col">Size on disk</th><th scope="col">Source</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
          <tbody>{data.installed.map((m) => (
            <tr key={m.id}>
              <th scope="row">{m.name}{m.update && !m.updating && <> <Chip kind="in2">Newer version</Chip></>}{m.kind === 'npu' && <> <Chip>NPU helper</Chip></>}{!m.engine && <div class="mut sm" style={{ fontWeight: 400 }}>No engine on this machine can run it.</div>}
                {m.kind === 'main' && m.source !== 'local' && m.repo && <div class="mono mut" style={{ fontWeight: 400 }}>{m.repo}</div>}
                {m.refusals_removed && <RemovedBanner>{m.accepted && <div class="sm">Accepted by {m.accepted.by} on {date(m.accepted.at)}.</div>}</RemovedBanner>}
                {m.previous !== null && !m.updating && <div class="r sm" style={{ fontWeight: 400, gap: '4px 14px' }}><span class="mut">The version before is still here ({bytes(m.previous)}).</span>
                  <button type="button" class="b s" aria-label={'Go back to the earlier ' + m.name} onClick={() => ask({ title: 'Go back to the earlier version?', text: `The newer version of ${m.name} is deleted. You can download it again later.${m.in_use ? ' The engine restarts, so replies being written then stop.' : ''}`, ok: 'Go back', run: async () => { await post(path(m) + '/back'); reload(); await refresh() } })}>Go back</button>
                  <button type="button" class="b s" aria-label={'Delete the earlier ' + m.name} onClick={() => ask({ title: 'Delete the earlier version?', text: `This frees ${bytes(m.previous ?? 0)}. You can’t go back to it then.`, ok: 'Delete', danger: true, run: async () => { await del(path(m) + '/previous'); reload() } })}>Delete it</button></div>}</th>
              <td data-l="Size on disk">{bytes(m.size)}</td><td data-l="Source">{{ huggingface: 'Hugging Face', openface: 'OpenFace', local: 'A share' }[m.source]}</td>
              <td><div class="r nw">
                {m.updating ? <a class="b" href="#/models/downloads">See the download</a> : m.update && <button type="button" class="b p" aria-label={'Update ' + m.name} onClick={() => setUpdating(m)}>Update</button>}
                {m.in_use ? <Chip kind="ok">In use</Chip> : m.kind === 'npu' ? <a class="b" href="#/engines/halogen/hardware">Set up</a> : m.engine && <Btn label={'Use ' + m.name} busy="Starting" run={() => use(m, now)}>Use</Btn>}
                {!m.in_use && <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.size)}. You can ${m.source === 'local' ? 'copy' : 'download'} it again later.`, ok: 'Delete', danger: true, run: async () => { await del('/models/' + encodeURIComponent(m.id)); say(m.name + ' deleted'); reload() } })}>Delete</button>}
              </div></td>
            </tr>
          ))}</tbody>
        </table></div>
      )}
      {data.installed.length > 0 && <div class="r"><p class="mut sm grow">halOS looks for newer versions twice a day. Nothing updates by itself.</p><Btn busy="Checking" run={check}>Check for newer versions</Btn></div>}
      {updating?.update && <UpdateModel m={updating} free={d.free} close={() => setUpdating(null)} />}
    </section>
  )
}

function UpdateModel({ m, free, close }: { m: InstalledModel; free: number; close: () => void }) {
  const { overview } = useStore()
  const [at, setAt] = useState<string | null>(null)
  const runs = m.in_use && ['running', 'starting'].includes(theEngine(overview)?.state ?? '')
  const { download, changes } = m.update!
  const run = async () => {
    await post(`/models/${encodeURIComponent(m.id)}/update`, runs && at ? { at: seconds(at) } : {})
    close()
    await refresh()
    go('/models/downloads')
  }
  return (
    <Dialog title={'Update ' + m.name} close={close}>
      <p class="mut">Its maker published a newer version. {download ? `${bytes(download)} to download. ` : ''}You can keep using the one you have until the new one is complete, and go back to it afterwards. {changes && <a href={changes} target="_blank" rel="noreferrer">See the changes</a>}</p>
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
            {j.kind === 'model' && live && <button type="button" class="b d" onClick={() => ask({ title: j.copy ? 'Stop copying?' : 'Cancel this download?', text: 'The part that is already here is deleted.', ok: j.copy ? 'Stop copying' : 'Cancel the download', danger: true, run: act(j, 'cancel') })}>Stop and delete</button>}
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

function Find({ free }: { free: number }) {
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
      <p class="mut lead">Search Hugging Face, the largest collection of open models. You see the ones an engine on this machine can run.</p>
      <form class="r" onSubmit={search}>
        <input class="in grow" style={{ width: 'auto' }} type="search" aria-label="Search models" placeholder="Search by name, or paste owner/name" value={q} onInput={(e) => type(e.currentTarget.value)} />
        <button class="b p" disabled={searching || !q.trim()}>{searching && <span class="spin" />}{searching ? 'Searching' : 'Search'}</button>
      </form>
      {error && <p class="err" role="alert"><Links text={error} /></p>}
      {direct && <section class="pn c"><h2 class="mono" style={{ fontSize: '16px' }}>{direct}</h2><Repo key={direct} repo={direct} free={free} /></section>}
      {hits && (hits.length ? <Hits hits={hits} free={free} /> : <section class="pn"><p class="mut">Nothing found. Try a shorter name.</p></section>)}
      {!hits && !direct && <Makers free={free} />}
      <WantToken />
    </>
  )
}

export const Tags = ({ tags }: { tags: string[] }) => <>{tags.map((t) => <Chip key={t} kind={t === 'Refusals removed' ? 'er' : ''}>{t}</Chip>)}</>

/** What an engine here runs. The rest waits behind a button. */
function Hits({ hits, free }: { hits: SearchHit[]; free: number }) {
  const [all, setAll] = useState(false)
  const run = hits.filter((h) => h.runs)
  const rest = hits.length - run.length
  const shown = all ? [...run, ...hits.filter((h) => !h.runs)] : run
  return (
    <>
      {shown.length > 0 && <section class="pn rows" style={{ paddingBlock: '8px 22px' }}><HitRows hits={shown} free={free} /></section>}
      {rest > 0 && <div class="r">
        <span class="mut grow">{run.length ? `${plain(rest, 'more model')} found that no engine on this machine seems to run.` : 'No engine on this machine seems to run any of the models found.'}</span>
        <button type="button" class="b" aria-pressed={all} onClick={() => setAll(!all)}>{all ? 'Hide them' : 'Show them'}</button>
      </div>}
    </>
  )
}

function HitRows({ hits, free }: { hits: SearchHit[]; free: number }) {
  const [open, setOpen] = useState<string | null>(null)
  return (
    <>{hits.map((h, i) => (
      <div key={h.repo} class="c" style={i ? undefined : { borderTop: 0 }}>
        <div class="r">
          <div class="grow"><b style={{ overflowWrap: 'anywhere' }}>{h.repo}</b><div class="mut sm">{plain(h.downloads, 'download')}{h.updated && ', updated ' + day(h.updated)}</div></div>
          {h.refusals_removed && <Chip kind="er">Refusals removed</Chip>}
          {h.gated && <Chip kind="wa">Needs access</Chip>}
          {h.runs ? <RunsOn engine={h.engine} /> : <Chip>No engine for it</Chip>}
          <button type="button" class="b" aria-expanded={open === h.repo} aria-label={(open === h.repo ? 'Close ' : 'See versions of ') + h.repo} onClick={() => setOpen(open === h.repo ? null : h.repo)}>{open === h.repo ? 'Close' : 'See versions'}</button>
        </div>
        {open === h.repo && <Repo repo={h.repo} free={free} />}
      </div>
    ))}</>
  )
}

const FIRST = 5

/** One maker: folds away, starts with a few models, and scrolls by itself once all are shown. */
function Maker({ maker, models, free }: { maker: string; models: SearchHit[]; free: number }) {
  const [open, setOpen] = useState(true)
  const [all, setAll] = useState(false)
  const id = useId()
  const more = models.length - FIRST
  return (
    <section class="pn c">
      <h3><button type="button" class="fold" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}><span aria-hidden="true">{open ? '▾' : '▸'}</span><span class="fill">{maker}</span><span class="mut sm">{plain(models.length, 'model')}</span></button></h3>
      <div id={id} hidden={!open}>
        <div class={'rows' + (all ? ' scroll' : '')} {...(all && { tabIndex: 0, role: 'region', 'aria-label': 'Models by ' + maker })}><HitRows hits={all ? models : models.slice(0, FIRST)} free={free} /></div>
        {more > 0 && <button type="button" class="b" style={{ marginTop: '14px' }} onClick={() => setAll(!all)}>{all ? 'Show fewer' : 'Show ' + more + ' more'}</button>}
      </div>
    </section>
  )
}

function Makers({ free }: { free: number }) {
  const { data, error } = useGet<{ makers: { maker: string; models: SearchHit[] }[] }>('/models/makers')
  const found = data?.makers.filter((m) => m.models.length) ?? []
  if (error) return <p class="mut"><Links text={error} /></p>
  if (!found.length) return null
  return (
    <>
      <div><h2>From community makers</h2><p class="mut lead">These people publish models for Halogen. halOS hasn’t tested them. “Refusals removed” means the maker changed the model so that it no longer turns requests down, including harmful ones.</p></div>
      {found.map((m) => <Maker key={m.maker} {...m} free={free} />)}
    </>
  )
}
const day = (s: string) => { const d = new Date(s); return isNaN(+d) ? s : d.toLocaleDateString('en-US', { day: 'numeric', month: 'short', year: 'numeric' }) }

function Repo({ repo, free }: { repo: string; free: number }) {
  const { data, error, reload } = useGet<RepoInfo>('/models/repo?source=huggingface&repo=' + encodeURIComponent(repo))
  const [pick, setPick] = useState(0)
  if (error) return <div class="c"><p class="err" role="alert"><Links text={error} /></p><Btn run={reload}>Try again</Btn></div>
  if (!data) return <p class="mut r" role="status"><span class="spin" />Reading the file list</p>
  const v = data.variants[pick]
  return (
    <div class="c box">
      {data.refusals_removed && <RemovedBanner />}
      {data.note && <p>{data.note}</p>}
      {!v ? <p class="mut">{data.engine ? 'There is nothing to download here.' : 'No engine on this machine can run this model.'} It holds {plain(data.files.length, 'file')}, {bytes(data.size)} in total.</p> : <>
        <fieldset style={{ border: 0, padding: 0, margin: 0 }}><legend style={{ fontWeight: 600, padding: '0 0 8px' }}>{data.variants.length > 1 ? 'Choose a version. Smaller ones use less memory and are a little less exact.' : 'Version'}</legend>
          {data.variants.map((x, i) => <label key={x.name} class="radio"><input type="radio" name={'v-' + repo} checked={pick === i} onChange={() => setPick(i)} /><span class="fill">{x.name}</span><span class="mut sm">{plain(x.files.length, 'file')}</span><b>{bytes(x.size)}</b></label>)}
        </fieldset>
        {v.size > free ? <p class="note wa">There is not enough room on the drive. {bytes(free)} is free.</p>
          : <Btn kind="p" busy="Starting" run={async () => wanted(data.repo.split('/')[1], data.refusals_removed && data.repo, { source: 'huggingface', repo: data.repo, files: v.files })}>Download {bytes(v.size)}</Btn>}
      </>}
    </div>
  )
}
