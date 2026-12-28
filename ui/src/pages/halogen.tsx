// The engine page. Changes stay in a draft until "Restart and apply", also while you visit another page.
import { useEffect, useRef, useState } from 'preact/hooks'
import { post, put, type Config, type EngineDetail, type Estimate, type Iommu, type InstalledModel, type Models, type NpuModel, type Setting, type System, type Updates } from '../api'
import { Progress, StartStop, WentBack, restart, use, wakeTime } from '../engine'
import { gib, num } from '../format'
import { activeJobs, ask, explain, go, refresh, say, set, useGet, useStore, signingOut } from '../store'
import { Bar, Btn, Chip, Copy, Dialog, EngineChip, Fit, Form, MemoryMap, RemovedBanner, RemovedMark, Tabs, Toggle, Wait, part } from '../ui'
import { download, modelsWatch, twins } from './models'
import { Setups } from './setups'
import { UpdatesPanel, WhenFields, day, seconds } from './updates'

let kept: { id: string; config: Config } | null = null // the draft, while another page is open
signingOut.add(() => { kept = null })

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b)
function changes(a: Config, b: Config): string[] {
  const keys = (x: 'values' | 'extra') => [...new Set([...Object.keys(a[x]), ...Object.keys(b[x])])].filter((k) => a[x][k] !== b[x][k])
  return [...keys('values'), ...keys('extra'), ...(a.mode !== b.mode ? ['mode'] : []), ...(same([...a.npu_models].sort(), [...b.npu_models].sort()) ? [] : ['npu'])]
}
const invalid = (s: Setting, v: string): string => {
  if (s.kind !== 'number' || v === '') return ''
  const n = Number(v)
  if (!isFinite(n)) return 'Type a number.'
  if (s.min !== undefined && n < s.min) return 'The lowest value is ' + num(s.min) + '.'
  if (s.max !== undefined && n > s.max) return 'The highest value is ' + num(s.max) + '.'
  return ''
}

export function Halogen({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  const id = sub[0]
  const asked = ['settings', 'hardware', 'loom', 'version', 'log'].includes(sub[1]) ? sub[1] : 'settings'
  const now = overview?.engines.find((e) => e.id === id)
  const { data, error, reload } = useGet<EngineDetail>('/engines/' + encodeURIComponent(id), modelsWatch(overview) + now?.version)
  const models = useGet<Models>('/models', modelsWatch(overview))
  const [draft, setDraft] = useState<Config | null>(kept?.id === id ? kept.config : null)
  const [est, setEst] = useState<Estimate | null>(null)

  const saved = data?.config
  // A draft belongs to the model it was made for.
  const config = draft && saved && draft.model === saved.model ? draft : saved
  const list = saved && config ? changes(saved, config) : []
  const edit = (patch: Partial<Config>) => { if (config) { const next = { ...config, ...patch }; kept = { id, config: next }; setDraft(next) } }
  const reset = () => { kept = null; setDraft(null) }

  const dirty = list.length > 0
  const body = JSON.stringify(config)
  useEffect(() => {
    if (!dirty || !config) { setEst(null); return }
    let live = true
    const t = setTimeout(() => post<Estimate>(`/engines/${id}/estimate`, config).then((e) => { if (live) setEst(e) }, (e) => { if (live) say(explain(e), true) }), 200)
    return () => { live = false; clearTimeout(t) }
  }, [body, dirty])
  useEffect(() => {
    document.documentElement.classList.toggle('lifted', dirty)
    return () => document.documentElement.classList.remove('lifted')
  }, [dirty])

  if (!data || !config || !saved || !now) return <Wait error={error || (overview && !now ? 'There is no engine with this name.' : '')} retry={reload} />

  const estimate = est ?? data.estimate
  const loom = isLoom(data.model, models.data)
  // Only some engines run Loom packages or use the NPU.
  const packages = data.settings.some((s) => s.only === 'loom')
  const npu = data.modes.some((m) => m.npu)
  const tab = asked === 'loom' && !packages ? 'settings' : asked
  const visible = data.settings.filter((s) => !s.only || s.only === (loom ? 'loom' : 'native'))
  const wrong = visible.filter((s) => invalid(s, config.values[s.key] ?? ''))
  const live = ['running', 'starting', 'installing', 'asleep'].includes(now.state)
  const save = async () => {
    const r = await put<{ restarted: boolean }>(`/engines/${id}/config`, config)
    reset()
    reload()
    await refresh()
    say(r.restarted ? 'Saved. ' + now.name + ' is restarting' : 'Saved')
  }
  const apply = async () => {
    if (estimate.verdict !== 'too_big') return save()
    ask({ title: 'Apply settings that may not fit?', text: estimate.text + ' The engine may not start.', ok: 'Apply anyway', danger: true, run: save })
  }
  const setValue = (s: Setting, v: string) => {
    const values = { ...config.values }
    if (v === s.default || v === '') delete values[s.key]
    else values[s.key] = v
    edit({ values })
  }
  const rows = (settings: Setting[]) => settings.map((s) => <Row key={s.key} s={s} value={config.values[s.key]} changed={config.values[s.key] !== saved.values[s.key]} set={(v) => setValue(s, v)} />)

  return (
    <>
      <div class="r">
        {now.experimental && <Chip kind="wa">Experimental</Chip>}<EngineChip e={now} /><span class="mut">{now.model ? now.model.name + ', version ' : 'Version '}{now.version}</span><span class="sp" />
        {now.state === 'running' && <><a class="b" href="#/chat">Open chat</a><Btn run={() => restart(now)}>Restart</Btn></>}
        <StartStop e={now} primary />
      </div>
      <Progress e={now} />
      <WentBack engine={id} />
      {data.model ? (
        <section class="pn c">
          <div class="r"><h2>Memory with these settings</h2><Fit est={estimate} /><span class="sp" /><span class="mut sm">Estimate, {gib(estimate.used_gib)} of {gib(estimate.total_gib)}</span></div>
          <MemoryMap est={estimate} height={48} legend="small" />
          {(estimate.verdict !== 'fits' || estimate.fix) && <div class="r"><p class="grow">{estimate.text}</p>{estimate.fix && <Btn run={() => edit({ values: { ...config.values, ...estimate.fix } })}>Make it fit</Btn>}</div>}
        </section>
      ) : (
        <section class="pn c"><h2>Choose a model first</h2><p class="mut lead">These settings depend on the model. halOS fills in the recommended ones when you choose it, and you can change them here afterward.</p><a class="b p" href={'#/models/get/' + data.id}>Choose a model</a></section>
      )}
      <Tabs base={'/engines/' + id} now={tab} label={now.name + ' sections'} items={[['settings', 'Settings'], ['hardware', npu ? 'GPU and NPU' : 'GPU'], ...(packages ? [['loom', 'Loom'] as [string, string]] : []), ['version', 'Version'], ['log', 'Log and container']]} />

      {tab === 'settings' && <Setups data={data} config={config} known={visible} edit={edit} reload={reload} />}
      {tab === 'settings' && <Settings settings={visible.filter((s) => s.only !== 'loom')} rows={rows} config={config} saved={saved} edit={edit} known={data.settings}
        model={<><ModelRow detail={data} installed={models.data?.installed ?? []} /><Sleep e={data} keeps={config.values.HALOGEN_CACHE_DIR} has={data.settings.some((s) => s.key === 'HALOGEN_CACHE_DIR')} /></>} />}
      {tab === 'hardware' && <Hardware data={data} config={config} edit={edit} changed={() => { reset(); reload() }} />}
      {tab === 'loom' && <Loom loom={loom} rows={rows(visible.filter((s) => s.only === 'loom'))} models={models.data} detail={data} />}
      {tab === 'version' && <UpdatesPanel only={data.id} />}
      {tab === 'log' && <Log id={id} body={now.state + now.version} />}

      {dirty && (
        <div class="stick r" role="region" aria-label="Unsaved changes">
          <div class="grow" style={{ flexBasis: '200px' }}><b>{list.length === 1 ? '1 change is' : list.length + ' changes are'} not saved</b><div class="sm" style={{ color: '#c4c8d0' }}>{wrong.length ? 'Check "' + wrong[0].label + '" first.' : live ? 'Replies being written now stop, and the model loads again.' : 'They are used the next time the engine starts.'}</div></div>
          <Btn run={reset}>Discard</Btn>
          <Btn kind="p" busy="Applying" disabled={wrong.length > 0} run={apply}>{live ? 'Restart and apply' : 'Save'}</Btn>
        </div>
      )}
    </>
  )
}

const loomEntry = (m: { id: string; repo?: string }, models: Models | null) => models?.recommended.find((c) => c.id === m.id || (!!m.repo && c.repo === m.repo))
function isLoom(m: { id: string } | null, models: Models | null): boolean {
  if (!m) return false
  const known = models?.installed.find((i) => i.id === m.id) ?? loomEntry(m, models)
  return known?.format === 'loom'
}

function ModelRow({ detail, installed }: { detail: EngineDetail; installed: InstalledModel[] }) {
  const mine = installed.filter((m) => m.kind === 'main' && (m.engines ?? [m.engine]).includes(detail.id))
  const select = useRef<HTMLSelectElement>(null)
  if (!detail.model) return null
  return (
    <section class="pn" style={{ paddingBottom: '6px' }}><h2 style={{ paddingBottom: '14px' }}>Model in use</h2>
      <div class="set">
        <div><b>Main model</b><p class="mut sm">Switching starts the engine again. Each model keeps its own settings, and a new one starts with the recommended ones. <a href={'#/models/get/' + detail.id}>Get more models</a></p></div>
        <div class="named">
        {detail.model.accepted && <RemovedMark accepted={detail.model.accepted} />}
        <select ref={select} class="in" aria-label="Main model" value={detail.model.id} onChange={(e) => {
          const m = mine.find((x) => x.id === e.currentTarget.value)
          e.currentTarget.value = detail.model!.id
          if (m) use({ ...m, engine: detail.id }, detail)
        }}>
          {!mine.some((m) => m.id === detail.model!.id) && <option value={detail.model.id}>{detail.model.name}</option>}
          {mine.map((m) => <option key={m.id} value={m.id}>{m.name}{twins(m, mine) && ' · ' + m.repo.split('/').pop()}{m.cant_run && ' (can’t run yet)'}</option>)}
        </select>
        </div>
      </div>
      {detail.model.refusals_removed && !detail.model.accepted && <div style={{ paddingBottom: '14px' }}><RemovedBanner /></div>}
    </section>
  )
}

const TIMES: [number, string][] = [[0, 'Never'], [15, 'After 15 minutes'], [30, 'After 30 minutes'], [60, 'After 1 hour'], [120, 'After 2 hours'], [240, 'After 4 hours'], [480, 'After 8 hours']]
/** Not part of the draft: it is saved at once, and the engine goes on. */
function Sleep({ e, keeps, has }: { e: EngineDetail; keeps: string | undefined; has: boolean }) {
  const { data, reload } = useGet<{ minutes: number }>('/sleep')
  if (!e.model || !data) return null
  return (
    <section class="pn" style={{ paddingBottom: '6px' }}><h2 style={{ paddingBottom: '14px' }}>Sleep when idle</h2>
      <div class="set">
        <div><b>Stop when nobody uses it</b><p class="mut sm">The engine gives its memory back, and the next message or request wakes it. Waking takes {wakeTime(e)}{e.load_seconds ? ', like the last start' : ''}. Apps wait that long for their first answer, and some give up sooner.</p>
          {has && keeps !== '1' && data.minutes > 0 && <p class="sm">Turn on “Keep conversations over a restart” below, so a long chat goes on quickly after waking.</p>}</div>
        <select class="in" aria-label="Sleep when idle" value={data.minutes} onChange={(x) => { const minutes = Number(x.currentTarget.value); put('/sleep', { minutes }).then(() => { say(minutes ? 'Saved' : 'The engine stays awake'); reload() }, (err) => { say(explain(err), true); reload() }) }}>
          {!TIMES.some(([n]) => n === data.minutes) && <option value={data.minutes}>After {data.minutes} minutes</option>}
          {TIMES.map(([n, t]) => <option key={n} value={n}>{t}</option>)}
        </select>
      </div>
    </section>
  )
}

const label = (s: Setting, v: string) => v === '' ? 'the engine decides' : s.kind === 'toggle' ? (v === '1' ? 'on' : 'off') : s.choices.find((c) => c.value === v)?.label ?? v

function Row({ s, value, changed, set }: { s: Setting; value: string | undefined; changed: boolean; set: (v: string) => void }) {
  const v = value ?? s.default
  const bad = invalid(s, value ?? '')
  // A switch with no known default needs a third position.
  const choices = s.kind === 'choice' ? s.choices : s.kind === 'toggle' && s.default === '' ? [{ value: '1', label: 'On' }, { value: '0', label: 'Off' }] : null
  return (
    <div class="set">
      <div>
        <div class="r" style={{ gap: '4px 10px' }}><b>{s.label}</b>{changed ? <Chip kind="in2">Changed</Chip> : value !== undefined && value !== s.default && <Chip>Not the default</Chip>}</div>
        <p class="mut sm">{s.help}</p>
        {s.note && Number(v || 1) > s.note.above && <p class={s.note.above ? 'note wa sm' : 'sm'}>{s.note.text}</p>}
        <div class="r" style={{ gap: '0 14px' }}><span class="mono mut">{s.key}</span>{value !== undefined && value !== s.default && <button type="button" class="b link" onClick={() => set(s.default)}>Use the default ({label(s, s.default)})</button>}</div>
      </div>
      <div class="c tight">
        {choices ? (
          <select class="in" aria-label={s.label} value={v} onChange={(e) => set(e.currentTarget.value)}>
            {!choices.some((c) => c.value === '') && s.default === '' && <option value="">Engine decides</option>}
            {v !== '' && !choices.some((c) => c.value === v) && <option value={v}>{v}</option>}
            {choices.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}
          </select>
        ) : s.kind === 'toggle' ? <Toggle on={v === '1'} label={s.label} set={(on) => set(on ? '1' : '0')} />
          : <input class="in" aria-label={s.label} aria-invalid={!!bad} inputMode={s.kind === 'number' ? 'decimal' : undefined} spellcheck={false} autocomplete="off" placeholder={s.default || 'Engine decides'} value={value ?? ''} onInput={(e) => set(e.currentTarget.value.trim())} />}
        {bad && <span class="err sm">{bad}</span>}
      </div>
    </div>
  )
}

function Settings(p: { settings: Setting[]; known: Setting[]; rows: (s: Setting[]) => preact.ComponentChildren; config: Config; saved: Config; edit: (c: Partial<Config>) => void; model: preact.ComponentChildren }) {
  const [q, setQ] = useState('')
  const [all, setAll] = useState(false)
  const find = q.trim().toLowerCase()
  const inUse = (s: Setting) => p.config.values[s.key] !== undefined
  const hits = p.settings.filter((s) => find ? (s.label + ' ' + s.help + ' ' + s.key).toLowerCase().includes(find) : all || !s.advanced || inUse(s))
  const groups = [...new Set(hits.map((s) => s.group))]
  return (
    <>
      <div class="r"><input class="in grow" type="search" style={{ width: 'auto' }} aria-label="Search settings" placeholder="Search settings or variable names" value={q} onInput={(e) => setQ(e.currentTarget.value)} />
        <button type="button" class="b" aria-pressed={all} onClick={() => setAll(!all)}>{all ? 'Show everyday settings' : 'Show all settings'}</button></div>
      <div class="flow wide">
      {!find && p.model}
      {groups.map((g) => <section key={g} class="pn" style={{ paddingBottom: '6px' }}><h2 style={{ paddingBottom: '14px' }}>{g}</h2>{p.rows(hits.filter((s) => s.group === g))}</section>)}
      {!hits.length && <p class="mut">No setting matches that. You can still add any variable by its name below.</p>}
      <Extra {...p} />
      </div>
    </>
  )
}

function Extra({ config, saved, edit, known }: { config: Config; saved: Config; edit: (c: Partial<Config>) => void; known: Setting[] }) {
  const [name, setName] = useState('')
  const [value, setValue] = useState('')
  const [error, setError] = useState('')
  const add = (e: Event) => {
    e.preventDefault()
    const k = name.trim().toUpperCase()
    if (!/^[A-Z_][A-Z0-9_]*$/.test(k)) return setError('A name has only letters, numbers and underscores, such as LLAMA_ARG_THREADS or HALOGEN_KEEPALIVE_TIMEOUT.')
    const listed = known.find((s) => s.key === k)
    if (listed) return setError('This one is on the page already, as "' + listed.label + '". Search for it above.')
    setError(''); setName(''); setValue('')
    edit({ extra: { ...config.extra, [k]: value.trim() } })
  }
  const remove = (k: string) => { const extra = { ...config.extra }; delete extra[k]; edit({ extra }) }
  return (
    <section class="pn c">
      <div><h2>Any other variable</h2><p class="mut" style={{ marginTop: '4px' }}>For settings this page does not show. Add one by name and halOS passes it to the engine.</p></div>
      {Object.entries(config.extra).map(([k, v]) => <div key={k} class="r"><code class="mono fill">{k}={v}</code>{saved.extra[k] !== v && <Chip kind="in2">Changed</Chip>}<button type="button" class="b d" aria-label={'Remove ' + k} onClick={() => remove(k)}>Remove</button></div>)}
      <form class="r" onSubmit={add}>
        <input class="in" style={{ flex: '2 1 220px', width: 'auto' }} aria-label="Variable name" placeholder="Name of the variable" spellcheck={false} autocomplete="off" value={name} onInput={(e) => setName(e.currentTarget.value)} />
        <input class="in" style={{ flex: '1 1 120px', width: 'auto' }} aria-label="Value" placeholder="Value" spellcheck={false} autocomplete="off" value={value} onInput={(e) => setValue(e.currentTarget.value)} />
        <button class="b" disabled={!name.trim()}>Add variable</button>
      </form>
      {error && <p class="err" role="alert">{error}</p>}
    </section>
  )
}

function Hardware({ data, config, edit, changed }: { data: EngineDetail; config: Config; edit: (c: Partial<Config>) => void; changed: () => void }) {
  const { overview } = useStore()
  const iommu = useGet<Iommu>('/iommu', '', 10000)
  const system = useGet<System>('/system')
  const noNpu = data.modes.some((m) => m.npu) ? system.data?.npu.why : null
  const [turn, setTurn] = useState<'off' | 'on' | null>(null)
  const io = iommu.data
  const waits = !!io && io.off !== io.off_next
  const done = () => { iommu.reload(); changed() }
  const mode = data.modes.find((m) => m.id === config.mode)
  const jobFor = (n: NpuModel) => activeJobs(overview).find((j) => j.model === n.id || j.title.includes(n.name))
  // Where the engine runs one model of a job at a time, turning one on turns the others off.
  const off = (n: NpuModel) => data.npu_models.filter((x) => x.id === n.id || (n.one && x.job === n.job)).map((x) => x.id)
  const flip = (n: NpuModel, on: boolean) => edit({ npu_models: on ? [...config.npu_models.filter((x) => !off(n).includes(x)), n.id] : config.npu_models.filter((x) => x !== n.id) })
  return (
    <>
      <p class="mut lead">{data.modes.some((m) => m.npu) ? 'The GPU runs the main model. The NPU is a second, low-power chip for small helper models. Changing between the first two restarts the engine.' : data.name + ' runs the model on the GPU. It doesn’t use the NPU.'}</p>
      <div class="g3" role="group" aria-label="What the engine runs on">{data.modes.map((m) => <button key={m.id} type="button" class="pick" aria-pressed={!io?.off && m.id === config.mode} onClick={() => io?.off ? setTurn('on') : edit({ mode: m.id })}><h2>{m.name}</h2><span class="mut sm">{m.text}</span></button>)}
        {(io?.can_change || io?.off) && <button type="button" class="pick" aria-pressed={io.off} onClick={() => { if (!io.off) setTurn('off') }}><h2>Graphics chip only, IOMMU off</h2><span class="mut sm">The model reads long prompts faster. The NPU can’t be used, and the machine has to restart.</span></button>}
      </div>
      {noNpu && !waits && <p class="note wa">{noNpu}</p>}
      {waits && <section class="note wa c"><p><b>The IOMMU is turned {io.off_next ? 'off' : 'on'} at the next restart of the machine.</b> {io.restart_at && `It restarts ${day(io.restart_at)}.`}</p>
        <div class="r"><button type="button" class="b" onClick={() => setTurn(io.off_next ? 'off' : 'on')}>{io.restart_at ? 'Change when' : 'Restart'}</button>
          <Btn run={async () => { await put('/iommu', { off: io.off }); done(); say('The IOMMU stays ' + (io.off ? 'off' : 'on')) }}>Don’t change it</Btn></div></section>}
      {turn && <TurnIommu off={turn === 'off'} engine={data.name} measured={data.modes.some((m) => m.npu)} close={() => setTurn(null)} done={done} />}
      {mode?.npu && !io?.off && (
        <section class="pn"><h2>Models on the NPU</h2><p class="mut" style={{ margin: '4px 0 14px' }}>Each one keeps some memory for itself. Turn on only what you use.</p>
          {HELPERS.filter(([job]) => data.npu_models.some((n) => n.job === job)).map(([job, title, what]) => { const its = data.npu_models.filter((n) => n.job === job); return <div key={job} class="c" style={{ paddingBlock: '14px' }}>
          <div><h3>{title}</h3><p class="mut sm">{what}{its[0].one && its.length > 1 ? ' ' + data.name + ' runs one of these at a time.' : ''}</p></div>
          <label class="f">Engine<select class="in"><option>{data.name}, on the NPU</option></select></label>
          <div class="rows">{its.map((n) => {
            const j = jobFor(n)
            return (
              <div key={n.id} class="r">
                <div class="grow" style={{ flexBasis: '180px' }}><b>{n.name}</b><div class="mono mut">{n.id}</div>{j && <div style={{ marginTop: '8px' }}><Bar part={part(j)} label={'Downloading ' + n.name} /></div>}</div>
                <span class="mut sm">{gib(n.memory_gib)} of memory</span>
                {n.installed ? <Toggle on={config.npu_models.includes(n.id)} label={n.name} set={(on) => flip(n, on)} />
                  : j ? <a class="b" href="#/models/downloads">See the download</a> : <Btn label={'Download ' + n.name} busy="Starting" run={async () => { await download({ catalog: n.id }, false); say('The download has started') }}>Download</Btn>}
              </div>
            )
          })}</div>
          </div> })}
        </section>
      )}
    </>
  )
}

/** The small models on the NPU, by what they are for. */
const HELPERS = [
  ['embed', 'Search: embeddings', 'Turns text into numbers, so that an app can search your documents.'],
  ['rerank', 'Search: reranking', 'Puts search results in order, best first.'],
  ['safety', 'Safety check', 'Says whether a text is safe.'],
  ['decide', 'Fixed-choice answers', 'Answers questions that have a set of options.'],
  ['short', 'Short jobs', 'Summaries and other small tasks.'],
  ['transcribe', 'Write down recordings', 'Also on the Speech page under Chat.'],
  ['speak', 'Read text aloud', 'Also on the Speech page under Chat.'],
  ['pictures', 'Pictures', 'Also on the Pictures page under Chat.'],
  ['other', 'Other', 'Small models for apps.'],
] as const

function TurnIommu({ off, engine, measured, close, done }: { off: boolean; engine: string; measured: boolean; close: () => void; done: () => void }) {
  const [at, setAt] = useState<string | null>(null)
  const { data } = useGet<Updates>('/updates')
  const halos = data?.items.find((u) => u.id === 'halos')
  const run = async () => {
    await put('/iommu', { off, ...(at !== null && { at: seconds(at) }) })
    if (at === null) {
      await post('/system/power', { action: 'restart' })
      return set({ power: 'restart' })
    }
    close()
    done()
    say('The machine restarts at the time you chose')
  }
  return (
    <Dialog title={off ? 'Turn the IOMMU off?' : 'Turn the IOMMU on?'} close={close}>
      {off ? <>
        <p>The IOMMU is a part of the processor that keeps devices from reading memory that isn’t theirs. It costs the GPU some speed.</p>
        <ul class="c tight" style={{ margin: 0, paddingLeft: '20px' }}>
          <li><b>Gain:</b> {measured ? <>prompts are read about 15% faster, as {engine}’s makers measured on one machine. Replies aren’t written faster.</> : <>prompts may be read faster. Nobody has measured it for {engine}.</>}</li>
          <li><b>No NPU:</b> models on the NPU are turned off. They stay on the drive.</li>
          <li><b>Less protection:</b> a device plugged into a USB4 port can read all of the machine’s memory. Choose this only where nobody you don’t trust can touch the machine.</li>
        </ul>
      </> : <p>The NPU can be used again, and devices are kept out of memory that isn’t theirs. Prompts are read a little slower. After the restart, choose here what the engine runs on.</p>}
      {halos?.previous && <p class="note wa">Afterwards you can’t go back to halOS {halos.previous} any more, until the next update. Its place on the drive is needed for this change.</p>}
      {halos?.downloaded && <p class="note">halOS {halos.downloaded} is downloaded, so this restart also installs it.</p>}
      <Form ok={at === null ? 'Restart the machine' : 'Restart later'} busy="Saving" danger={off} run={run} onCancel={close}>
        <WhenFields now="Restart the machine now" at={at} set={setAt} />
        <p class="mut sm">Chat and connected apps stop while it restarts, and the model loads again. You can change this back at any time.</p>
      </Form>
    </Dialog>
  )
}

function Loom({ loom, rows, models, detail }: { loom: boolean; rows: preact.ComponentChildren[]; models: Models | null; detail: EngineDetail }) {
  const installed = (models?.installed ?? []).filter((m) => m.kind === 'main' && isLoom(m, models))
  const more = (models?.recommended ?? []).filter((c) => c.format === 'loom' && c.state === 'available')
  return (
    <>
      <p class="mut lead">Loom runs models that come as ready-made packages, inside the same engine and with the same address. A package takes the place of the main model while it is in use.</p>
      <section class="pn"><h2 style={{ paddingBottom: '14px' }}>Loom models on this machine</h2>
        {installed.length ? <div class="rows">{installed.map((m) => <div key={m.id} class="r"><b class="grow named">{m.refusals_removed && <RemovedMark accepted={m.accepted} />}<span>{m.name}</span></b>{m.in_use ? <Chip kind="ok">In use</Chip> : <Btn busy="Starting" run={() => use({ ...m, engine: detail.id }, detail)}>Use this model</Btn>}</div>)}</div>
          : <p class="mut">None yet.</p>}
      </section>
      {more.length > 0 && <section class="pn"><h2 style={{ paddingBottom: '14px' }}>Loom models you can download</h2><div class="rows">{more.map((c) => <div key={c.id} class="r"><div class="grow"><b>{c.name}</b>{c.refusals_removed && <> <Chip kind="er">Refusals removed</Chip></>}<p class="mut sm">{c.text}</p></div><Btn label={'See ' + c.name} run={() => go('/models/get/halogen')}>See this model</Btn></div>)}</div></section>}
      {loom ? rows.length > 0 && <section class="pn" style={{ paddingBottom: '6px' }}><h2 style={{ paddingBottom: '14px' }}>Loom settings</h2>{rows}</section>
        : <p class="mut">Loom settings show here while a Loom model is in use.</p>}
      <p class="mut sm">Loom packages come from textiles, a community project. <a href="https://github.com/peonist-ai/textiles/issues" target="_blank" rel="noreferrer">Report a problem with a package</a></p>
    </>
  )
}

function Log({ id, body }: { id: string; body: string }) {
  const log = useGet<{ text: string }>(`/engines/${id}/logs?lines=300`, body, 3000)
  const command = useGet<{ text: string }>(`/engines/${id}/command`, body)
  const box = useRef<HTMLPreElement>(null)
  const follow = useRef(true)
  useEffect(() => { const b = box.current; if (b && follow.current) b.scrollTop = b.scrollHeight }, [log.data?.text])
  return (
    <>
      <section class="pn c">
        <div class="r"><div class="grow"><h2>Engine log</h2><p class="mut sm">What the engine reports, newest at the bottom. It updates by itself.</p></div>{log.data?.text && <Copy text={log.data.text} />}</div>
        {log.data ? log.data.text ? <pre ref={box} class="log" tabIndex={0} onScroll={(e) => { const b = e.currentTarget; follow.current = b.scrollHeight - b.scrollTop - b.clientHeight < 40 }}>{log.data.text}</pre> : <p class="mut">The log is empty. It fills when the engine starts.</p> : <p class={log.error ? 'err' : 'mut'}>{log.error || 'Loading'}</p>}
      </section>
      <section class="pn c">
        <div class="r"><div class="grow"><h2>The container halOS runs</h2><p class="mut sm">halOS builds this command from your saved settings. It is here to read, and you never need to type it.</p></div>{command.data && <Copy text={command.data.text} />}</div>
        {command.data ? <pre style={{ whiteSpace: 'pre-wrap' }} tabIndex={0}>{command.data.text}</pre> : <p class={command.error ? 'err' : 'mut'}>{command.error || 'Loading'}</p>}
      </section>
    </>
  )
}
