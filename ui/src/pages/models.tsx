import { useState } from 'preact/hooks'
import { api, del, post, type AudioModels, type InstalledModel, type Job, type Models, type PictureModels, type Overview, type RepoInfo } from '../api'
import { use } from '../engine'
import { bytes, num, plain, web } from '../format'
import { ModelPrice } from '../money'
import { FilterBar, GroupBy, NOTHING, Params, matches, narrowed, short, type Facts, type Filter, type Group, under } from './filters'
import { ModelAdapters, onFor, useAdapters } from './adapters'
import { Get } from './find'
import { ask, go, refresh, say, theEngine, useGet, useStore } from '../store'
import { Links } from './huggingface'
import { FromShare } from './shares'
import { audioUse } from './sounds'
import { WhenFields, seconds } from './updates'
import { Empty, Bar, Btn, Chip, Dialog, Form, RemovedBanner, RemovedMark, Segments, Tabs, Wait, left, part } from '../ui'

export const modelJobs = (o: Overview | null) => (o?.jobs ?? []).filter((j) => j.kind === 'model')
// Changes whenever a download or the engine moves on, so that the lists load again.
export const modelsWatch = (o: Overview | null) => modelJobs(o).map((j) => j.id + j.state).join() + theEngine(o)?.state + theEngine(o)?.model?.id

export async function download(body: { catalog: string } | { source: string; repo: string; files?: string[] }, show = true) {
  await post('/models/download', body)
  await refresh()
  if (show) go('/models/downloads')
}

/** Asks first about a model without refusals, each time. */
export function wanted(name: string, removed: string | false, body: Parameters<typeof download>[0]) {
  if (!removed) return download(body)
  ask({ title: 'Download ' + name + '?', text: '', ok: 'Accept and download', removed, run: () => download(body) })
}

/** Two versions can have the same name from their maker. Then the repository tells them apart. */
export const twins = (m: { id: string; name: string }, all: { id: string; name: string }[]) => all.some((x) => x.id !== m.id && x.name === m.name)

export function ModelsPage({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  // "recommended" and "find" were tabs of their own; links to them still work.
  const tab = ['installed', 'share', 'downloads'].includes(sub[0]) ? sub[0] : 'get'
  const { data, error, reload } = useGet<Models>('/models', modelsWatch(overview))
  return (
    <>
      <Tabs base="/models" now={tab === 'share' ? 'installed' : tab} label="Model sections" items={[['get', 'Get models'], ['installed', 'My models']]} />
      {(tab === 'get' || tab === 'installed') && <Strip />}
      {tab === 'downloads' ? <Downloads models={data} /> : tab === 'share' ? <FromShare data={data} reload={reload} /> : !data ? <Wait error={error} retry={reload} />
        : tab === 'get' ? <Get data={data} engine={sub[1] ?? ''} /> : <Installed data={data} reload={reload} />}
    </>
  )
}

/** What is on the way, above both lists. */
function Strip() {
  const { overview } = useStore()
  const jobs = modelJobs(overview).filter((j) => UNFINISHED[j.state])
  if (!jobs.length) return null
  const act = (j: Job, what: string) => async () => { await post(`/jobs/${encodeURIComponent(j.id)}/${what}`); await refresh() }
  return (
    <section class="pn c tight" aria-label="Downloads">
      {jobs.map((j) => {
        const p = part(j)
        return (
          <div key={j.id} class="r dl">
            <span class="grow"><b>{UNFINISHED[j.state]}: {j.title}</b> <span class="mut sm">{p !== null && Math.floor(p * 100) + '%. '}{j.state === 'running' && left(j)}</span></span>
            {j.state === 'running' ? <Btn busy="Pausing" label={'Pause ' + j.title} run={act(j, 'pause')}>Pause</Btn> : <Btn busy="Resuming" label={'Resume ' + j.title} run={act(j, 'resume')}>{j.state === 'failed' ? 'Try again' : 'Resume'}</Btn>}
            {p !== null && <Bar part={p} label={j.title} kind={j.state === 'running' ? undefined : j.state === 'failed' ? 'failed' : 'paused'} />}
          </div>
        )
      })}
      <a href="#/models/downloads">See downloads</a>
    </section>
  )
}

/** Versions of the same model together, in the order of the first of each. What halOS can't place comes last. */
function byFamily<T extends { family: string }>(all: T[]): [string, T[]][] {
  const groups = new Map<string, T[]>()
  for (const m of all) groups.set(m.family, [...(groups.get(m.family) ?? []), m])
  return [...groups].sort((a, b) => Number(!a[0]) - Number(!b[0]))
}

type Sort = 'name' | 'size'
const total = (list: InstalledModel[]) => list.reduce((a, m) => a + m.size, 0)
/** Who made it, or where it came from. */
const maker = (m: InstalledModel) => m.source === 'local' ? 'Copied from a share' : m.repo.split('/')[0]

/** Only what halOS knows: nothing is guessed from a name. */
const can = (m: InstalledModel) => m.kind === 'npu' ? ['NPU helper'] : m.makes ? [m.makes] : !m.engine ? [] : ['Chat', ...(m.tags.includes('Reads images') ? ['Reads images'] : []), ...(m.context && m.context >= 1_000_000 ? ['Long context'] : [])]
const facts = (m: InstalledModel): Facts => ({
  name: m.name, family: m.family, maker: maker(m), engine: m.engine ?? '', engines: m.engines, kinds: can(m), params: m.params, active: m.active,
  bytes: m.size, fit: null, removed: m.refusals_removed,
})

/** A model that runs beside the chat model: pictures or audio. */
interface Beside { kind: 'images' | 'audio'; id: string; name: string; engine: string; makes: string; download: number }

function Installed({ data, reload }: { data: Models; reload: () => void }) {
  const { overview } = useStore()
  const now = theEngine(overview)
  const d = data.disk
  const [updating, setUpdating] = useState<InstalledModel | null>(null)
  const [sort, setSort] = useState<Sort>('name')
  const [helpers, setHelpers] = useState(false)
  const [open, setOpen] = useState<string[]>([])
  const [filter, setFilter] = useState<Filter>(NOTHING)
  const [only, setOnly] = useState('')
  const [group, setGroup] = useState<Group>('engine')
  const jobs = modelJobs(overview).map((j) => j.id + j.state).join()
  const pictures = useGet<PictureModels>('/images', jobs)
  const audio = useGet<AudioModels>('/audio', jobs)
  const adapters = useAdapters(jobs)
  const path = (m: InstalledModel) => '/models/' + encodeURIComponent(m.id)
  const check = async () => {
    const { found } = await post<{ found: number }>('/models/check')
    reload()
    say(found ? plain(found, 'model') + ' with a newer version' : 'Every model is up to date')
  }
  const engineName = (id: string) => { const e = overview?.engines.find((e) => e.id === id); return e && short(e.name) }
  const enginesFor = (m: InstalledModel) => m.engines?.length ? m.engines : m.engine ? [m.engine] : []
  const experimental = (m: InstalledModel) => !!overview?.engines.find((e) => e.id === m.engine)?.experimental
  const beside: Beside[] = [
    ...(pictures.data?.models.filter((m) => m.state === 'installed').map((m): Beside => ({ kind: 'images', id: m.id, name: m.name, engine: 'images', makes: 'Pictures', download: m.download })) ?? []),
    ...(audio.data?.models.filter((m) => m.state === 'installed').map((m): Beside => ({ kind: 'audio', id: m.id, name: m.name, engine: 'audio', makes: m.makes, download: m.download })) ?? []),
  ]
  const besideFacts = (m: Beside): Facts => ({ name: m.name, family: '', maker: '', engine: m.engine, kinds: [m.makes], bytes: m.download, fit: null, removed: false })
  const shown = data.installed.filter((m) => matches({ ...facts(m), repo: m.repo }, filter, only))
  const besideShown = beside.filter((m) => matches(besideFacts(m), filter, only))
  const some = narrowed(filter, only)
  const main = shown.filter((m) => m.kind === 'main')
  const npu = shown.filter((m) => m.kind === 'npu')
  const runs = main.filter((m) => m.engine)
  const stuck = main.filter((m) => !m.engine)
  const running = npu.filter((m) => m.in_use).length
  const bySort = (a: [string, InstalledModel[]], b: [string, InstalledModel[]]) => sort === 'size' ? total(b[1]) - total(a[1]) : a[0].localeCompare(b[0])
  // Versions of one model stand together. A model with no other version needs no heading.
  const sets = (list: InstalledModel[]) => [...byFamily(list)].flatMap(([family, l]): [string, InstalledModel[]][] => family && l.length > 1 ? [[family, l]] : l.map((m) => [m.name, [m]])).sort(bySort)
  const toggle = (id: string) => setOpen(open.includes(id) ? open.filter((x) => x !== id) : [...open, id])
  const clear = () => { setFilter(NOTHING); setOnly('') }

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
              {m.kind === 'main' && enginesFor(m).map((id) => <Chip key={id} kind="in2">{engineName(id)}</Chip>)}
              {experimental(m) && <Chip kind="wa">Experimental</Chip>}
              {can_.filter((t) => t !== 'Chat').map((t) => <Chip key={t}>{t}</Chip>)}
              {m.format === 'loom' && !m.makes && enginesFor(m).length < 2 && <Chip>Loom</Chip>}
              {m.update && !m.updating && <Chip kind="wa">Newer version</Chip>}
              {m.cant_run && <Chip kind="wa">Can’t run yet</Chip>}
              {onFor(adapters.data, m.id) > 0 && <Chip>{plain(onFor(adapters.data, m.id), 'adapter')} on</Chip>}
            </span>
            {(!!m.params || !!m.price) && <span class="mut sm">{!!m.params && <><Params m={m} /> parameters. </>}{m.price && <ModelPrice price={m.price} />}</span>}
          </div>
          <span class="mr-size">{bytes(m.size)}</span>
          <div class="r nw mr-do">
            {m.kind === 'npu' ? (m.in_use ? <Chip kind="ok">In use</Chip> : <a class="b" href="#/engines/halogen/hardware">Set up</a>)
              : m.makes === '3D models' ? (m.in_use ? <Chip kind="ok">In use</Chip> : <a class="b" href="#/chat/3d">Make a 3D model</a>)
              : m.makes ? <a class="b" href={'#/chat/' + audioUse(m.makes)[0]}>{audioUse(m.makes)[1]}</a>
                : m.in_use ? <Chip kind="ok">In use</Chip> : m.engine && <Btn label={'Use ' + m.name} busy="Starting" run={() => use(m, now)}>Use</Btn>}
          </div>
        </div>
        {m.refusals_removed && !m.accepted && <div class="mr-more"><RemovedBanner /></div>}
        {m.cant_run && <div class="mr-more"><p class="note wa">{m.cant_run}</p></div>}
        {is && <div class="mr-more">
          <dl class="facts sm">
            <div><dt>Maker</dt><dd>{m.source === 'local' ? maker(m) : <span class="mono">{m.repo}</span>}</dd></div>
            {m.source !== 'local' && <div><dt>From</dt><dd>{m.source === 'huggingface' ? 'Hugging Face' : (m.source === 'openface' ? 'OpenFace' : 'Pirate Face') + '. Hugging Face didn’t confirm these files.'}</dd></div>}
            {m.context && <div><dt>Longest conversation</dt><dd>{num(m.context)} tokens</dd></div>}
            {!m.engine && <div><dt>Engine</dt><dd>No engine on this machine can run it.</dd></div>}
          </dl>
          {m.previous !== null && !m.updating && <div class="r sm"><span class="mut">The version before is still here ({bytes(m.previous)}).</span>
            <button type="button" class="b link" aria-label={'Go back to the earlier ' + m.name} onClick={() => ask({ title: 'Go back to the earlier version?', text: `The newer version of ${m.name} is deleted. You can download it again later.${m.in_use ? ' The engine restarts, so replies being written then stop.' : ''}`, ok: 'Go back', run: async () => { await post(path(m) + '/back'); reload(); await refresh() } })}>Go back</button>
            <button type="button" class="b link" aria-label={'Delete the earlier ' + m.name} onClick={() => ask({ title: 'Delete the earlier version?', text: `This frees ${bytes(m.previous ?? 0)}. You can’t go back to it then.`, ok: 'Delete', danger: true, run: async () => { await del(path(m) + '/previous'); reload() } })}>Delete it</button></div>}
          {adapters.data && <ModelAdapters model={m} all={adapters.data} reload={adapters.reload} />}
          <div class="r">
            {m.kind === 'main' && !m.makes && enginesFor(m).slice(1).map((id) => <Btn key={id} label={'Use ' + m.name + ' on ' + engineName(id)} busy="Starting" run={() => use({ ...m, engine: id }, now)}>Use on {engineName(id)}</Btn>)}
            {m.updating ? <a class="b" href="#/models/downloads">See the download</a> : m.update && <button type="button" class="b p" aria-label={'Update ' + m.name} onClick={() => setUpdating(m)}>Update</button>}
            {!m.in_use && <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.size)}. You can ${m.source === 'local' ? 'copy' : 'download'} it again later.`, ok: 'Delete', danger: true, run: async () => { await del(path(m)); say(m.name + ' deleted'); reload() } })}>Delete</button>}
            {m.in_use && <span class="mut sm">It can’t be deleted while it is in use.</span>}
          </div>
        </div>}
      </li>
    )
  }
  const section = (title: string, list: InstalledModel[], besides: Beside[] = [], note?: string) => list.length + besides.length > 0 && (
    <section key={title} class="pn c tight">
      <div class="r"><h2>{title}</h2><span class="sp" /><span class="mut sm">{plain(list.length + besides.length, 'model')}, {bytes(total(list) + besides.reduce((a, m) => a + m.download, 0))}</span></div>
      {note && <p class="mut sm">{note}</p>}
      {sets(list).map(([name, l]) => l.length === 1 ? <ul key={l[0].id} class="ml">{row(l[0])}</ul> : (
        <div key={name} class="fam">
          <div class="r"><h3>{name}</h3><span class="mut sm">{l.length} versions, {bytes(total(l))}</span></div>
          <ul class="ml">{[...l].sort((a, b) => Number(b.in_use) - Number(a.in_use) || (sort === 'size' ? b.size - a.size : a.name.localeCompare(b.name))).map(row)}</ul>
        </div>
      ))}
      {besides.length > 0 && <ul class="ml">{besides.map((m) => (
        <li key={m.id} class="mr beside">
          <div class="mr-head">
            <span />
            <div class="mr-what"><b>{m.name}</b><span class="tagline"><Chip>{m.makes}</Chip></span></div>
            <span class="mr-size">{bytes(m.download)}</span>
            <div class="r mr-do">
              <a class="b" href={'#/chat/' + (m.kind === 'images' ? 'pictures' : audioUse(m.makes)[0])}>{m.kind === 'images' ? 'Make pictures' : audioUse(m.makes)[1]}</a>
              <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + '?', text: `This frees ${bytes(m.download)}. You can download it again later.`, ok: 'Delete', danger: true, run: async () => { await del(`/${m.kind}/${m.id}`); say(m.name + ' deleted'); await refresh(); (m.kind === 'images' ? pictures : audio).reload() } })}>Delete</button>
            </div>
          </div>
        </li>
      ))}</ul>}
    </section>
  )
  const order = [...[...(overview?.engines ?? [])].sort((a, b) => Number(!!a.experimental) - Number(!!b.experimental)).map((e): [string, string] => [e.id, short(e.name)]), ['images', 'stable-diffusion.cpp'] as [string, string], ['audio', 'audio.cpp'] as [string, string]]
  const all = [...data.installed.map((m) => ({ ...facts(m), bytes: m.size })), ...beside.map(besideFacts)]
  // A few models can be taken in at a glance, without tools for finding one.
  const many = data.installed.length + beside.length > 3
  return (
    <>
      <section class="pn c">
        <div class="r"><h2>Room for models</h2><span class="sp" /><span class="mut">{bytes(d.free)} free of {bytes(d.total)}</span></div>
        <Segments height={12} parts={[{ name: 'Models', size: d.models, text: bytes(d.models), color: 'var(--s1)' }, { name: 'Everything else', size: d.total - d.free - d.models, text: bytes(Math.max(0, d.total - d.free - d.models)), color: 'var(--s2)' }, { name: 'Free', size: d.free, text: bytes(d.free) }]} legend="small" />
        <div class="r"><a class="b" href="#/models/share">Copy to or from a share or USB drive</a></div>
      </section>
      {!data.installed.length && !beside.length && <Empty title="No models here yet" icon="M12 3l8 4v10l-8 4-8-4V7zM4 7l8 4 8-4M12 11v10" actions={<a class="b p" href="#/models/get">Choose a model</a>}>
        <p class="mut">A model is what answers you. halOS picks the ones that suit this machine.</p></Empty>}
      {many && <>
        <FilterBar all={all} filter={filter} set={setFilter} engine={only} setEngine={setOnly} engines={order} label="Search your models" placeholder="Search by name or maker" />
        <div class="r">
          <span class="mut sm grow" role="status">{some && <>{shown.length + besideShown.length} of {plain(all.length, 'model')}</>}</span>
          {some && <button type="button" class="b link" onClick={clear}>Show all</button>}
          <div class="seg" role="group" aria-label="Sort by">{([['name', 'Name'], ['size', 'Largest']] as const).map(([k, label]) => <button key={k} type="button" aria-pressed={sort === k} onClick={() => setSort(k)}>{label}</button>)}</div>
          <GroupBy now={group} set={setGroup} />
        </div>
      </>}
      {group === 'engine' || !many ? order.map(([id, name]) => section(name, runs.filter((m) => under(facts(m), only) === id), besideShown.filter((m) => m.engine === id), id === 'images' || id === 'audio' ? 'These run beside your chat model.' : undefined))
        : <>{section('Chat models', runs.filter((m) => !m.makes))}{section('Pictures, sound and speech', runs.filter((m) => m.makes), besideShown, 'These run beside your chat model, or take its place.')}</>}
      {npu.length > 0 && <section class="pn c tight">
        <div class="r"><h2>NPU helpers</h2><span class="mut sm grow">{running} in use, {npu.length} installed, {bytes(total(npu))}</span>
          {!some && <button type="button" class="b" aria-expanded={helpers} onClick={() => setHelpers(!helpers)}>{helpers ? 'Hide' : 'Show'}</button>}</div>
        {(helpers || some) && <ul class="ml">{npu.map(row)}</ul>}
      </section>}
      {section('No engine can run these', stuck)}
      {some && !shown.length && !besideShown.length && <section class="pn c"><p class="mut">No installed model matches.</p><button type="button" class="b" onClick={clear}>Show all</button></section>}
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
  if (!jobs.length) return <Empty title="No downloads yet" icon="M12 4v11M7 11l5 5 5-5M5 20h14" actions={<a class="b p" href="#/models/get">See recommended models</a>}><p class="mut">Pick a model and its progress shows here.</p></Empty>
  return (
    <>{jobs.map((j) => {
      const live = j.state === 'running' || j.state === 'paused'
      const m = j.state === 'done' && j.model ? models?.installed.find((x) => x.id === j.model) : undefined
      const p = part(j)
      return (
        <section key={j.id} class="pn c">
          <div class="r"><div class="r grow"><h2>{j.title}</h2><Chip kind={JOB[j.state][1]}>{j.copy && j.state === 'running' ? 'Copying' : JOB[j.state][0]}</Chip></div>
            {j.kind === 'model' && j.state === 'running' && <Btn busy="Pausing" run={act(j, 'pause')}>Pause</Btn>}
            {j.kind === 'model' && (j.state === 'paused' || j.state === 'failed') && <Btn busy="Resuming" run={act(j, 'resume')}>{j.state === 'failed' ? 'Try again' : 'Resume'}</Btn>}
            {j.kind === 'model' && live && <button type="button" class="b d" onClick={() => ask({ title: j.copy ? 'Stop copying?' : 'Cancel this download?', text: j.sends ? 'The part that is already copied there is deleted.' : 'The part that is already here is deleted.', ok: j.copy ? 'Stop copying' : 'Cancel the download', danger: true, run: act(j, 'cancel') })}>Stop and delete</button>}
            {m?.kind === 'main' && m.engine && (m.in_use ? <Chip kind="ok">In use</Chip> : <Btn busy="Starting" run={() => use(m, theEngine(overview))}>Use this model</Btn>)}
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

const UNFINISHED: Partial<Record<Job['state'], string>> = { running: 'Downloading', paused: 'Paused', failed: 'Did not finish' }

export const Tags = ({ tags }: { tags: string[] }) => <>{tags.map((t) => <Chip key={t} kind={t === 'Refusals removed' ? 'er' : ''}>{t}</Chip>)}</>

export const sameRepo = (a: string | null | undefined, b: string) => a?.toLowerCase() === b.toLowerCase()

export function Repo({ repo, free, here }: { repo: string; free: number; here: InstalledModel[] }) {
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
        {v.cant_run && <p class="note wa">{v.cant_run}</p>}
        {v.size > free ? <p class="note wa">There is not enough room on the drive. {bytes(free)} is free.</p>
          : <Btn kind={v.cant_run ? '' : 'p'} busy="Starting" run={async () => wanted(data.repo.split('/')[1], data.refusals_removed && data.repo, { source: 'huggingface', repo: data.repo, files: v.files })}>Download {v.cant_run ? 'anyway, ' : ''}{bytes(v.size)}</Btn>}
      </>}
    </div>
  )
}
