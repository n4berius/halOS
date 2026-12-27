// The setups above an engine's settings: the recommended one, what last worked, the ones saved
// under a name and the ready-made ones, with pasting and sharing one.
import { useState } from 'preact/hooks'
import { del, post, type Config, type EngineDetail, type Save, type Setting, type Setup } from '../api'
import { ago, num } from '../format'
import { ask, say } from '../store'
import { Chip, Copy, Dialog, Form } from '../ui'
import { inUse, readSetup, sameSettings, shareText, withSetup, type Values } from '../setups'

const FROM = { engine: 'From the engine’s makers', model: 'From the model’s maker', user: 'Shared by a user', halos: 'halOS suggestion' }
const FIT = { fits: ['ok', 'Fits'], tight: ['wa', 'Tight'], too_big: ['er', 'Too big for this machine'] } as const
const ISSUES = 'https://github.com/n4berius/halOS/issues/new'

const word = (s: Setting, v: string) => v === '' ? 'not set' : s.kind === 'toggle' ? (v === '1' ? 'on' : 'off') : s.choices.find((c) => c.value === v)?.label ?? (/^\d{4,}$/.test(v) ? num(Number(v)) : v)

function Lines({ values, known }: { values: Values; known: Setting[] }) {
  return <ul class="sm changes">{Object.entries(values).map(([k, v]) => { const s = known.find((x) => x.key === k); return <li key={k} title={k}>{s ? s.label + ': ' + word(s, v) : k + '=' + v}</li> })}</ul>
}

export function Setups({ data, config, known, edit, reload }: { data: EngineDetail; config: Config; known: Setting[]; edit: (c: Partial<Config>) => void; reload: () => void }) {
  const [open, setOpen] = useState<'paste' | 'share' | 'save' | null>(null)
  const [all, setAll] = useState(false)
  if (!data.model || !data.recommended) return null
  const { sizing, setups, recommended, remembered: { worked, saves } } = data
  // Ready-made ones, pasting and sharing need the engine to say which settings may be shared.
  const shareable = data.shareable.length > 0
  const told = () => say('The settings below have changed. Nothing is applied until you choose ' + (data.state === 'stopped' || data.state === 'failed' ? 'Save.' : 'Restart and apply.'))
  // Some settings of one setup, on top of what the form has.
  const before = setups.find((s) => inUse(config.values, s.values, sizing, known))
  const choose = (values: Values) => {
    edit({ values: withSetup(config.values, values, [...sizing, ...Object.keys(before?.values ?? {})], known) })
    told()
  }
  // Everything the form holds.
  const whole = (c: Config) => { edit({ values: c.values, extra: c.extra, mode: c.mode, npu_models: c.npu_models }); told() }
  const holds = (c: Config) => sameSettings(config, c, known)
  const drop = (s: Save) => ask({
    title: 'Delete the saved setup “' + s.name + '”?', text: '', ok: 'Delete', danger: true,
    run: async () => { await del(`/engines/${data.id}/saves/${s.id}`); reload() },
  })
  const card = (key: string, name: string, used: boolean, use: () => void, body: preact.ComponentChildren, verdict?: Setup['verdict'] | null, remove?: () => void) => (
    <div key={key} class={'setup' + (used ? ' used' : '')}>
      <div class="r" style={{ gap: '4px 10px' }}><h3 class="grow" style={{ flexBasis: '140px', overflowWrap: 'anywhere' }}>{name}</h3>{verdict && <Chip kind={FIT[verdict][0]}>{FIT[verdict][1]}</Chip>}</div>
      {body}
      <span class="sp" />
      <div class="r">
        {used ? <Chip kind="in2">Chosen</Chip> : <button type="button" class="b" aria-label={'Use the setup ' + name} onClick={use}>Use this</button>}
        {remove && <button type="button" class="b d" aria-label={'Delete the setup ' + name} onClick={remove}>Delete</button>}
      </div>
    </div>
  )
  // What a saved setup changes, next to the recommended one: also what it leaves as it usually is.
  const differs = (c: Config) => {
    const value = (of: Config, k: string) => of.values[k] ?? known.find((s) => s.key === k)?.default ?? ''
    const keys = [...new Set([...Object.keys(recommended.values), ...Object.keys(c.values)])]
    const values = Object.fromEntries(keys.filter((k) => value(c, k) !== value(recommended, k)).map((k) => [k, value(c, k)]))
    const extra = c.extra
    const named = (ids: string[]) => ids.map((id) => data.npu_models.find((m) => m.id === id)?.name ?? id).sort().join(', ')
    const npu = named(c.npu_models) === named(recommended.npu_models) ? null : named(c.npu_models) || 'none'
    const n = Object.keys(values).length + Object.keys(extra).length
    if (!n && npu === null) return <p class="mut sm">The recommended settings.</p>
    return <>
      {n > 0 && <Lines values={{ ...values, ...extra }} known={known} />}
      {npu !== null && <p class="sm">Models on the NPU: {npu}</p>}
    </>
  }
  const cards: { chosen: boolean; view: preact.ComponentChildren }[] = [
    { chosen: holds(recommended), view: card('recommended', 'Recommended', holds(recommended), () => whole(recommended), <p class="sm">What halOS chooses for this model on this machine.</p>) },
    ...(worked ? [{ chosen: holds(worked.config), view: card('worked', 'Last working', holds(worked.config), () => whole(worked.config),
      <><p class="sm">What this model last started and answered with{worked.engine_version && ', on version ' + worked.engine_version}{worked.at > 1 && ', ' + ago(worked.at).toLowerCase()}. halOS keeps it by itself.</p>{differs(worked.config)}</>) }] : []),
    ...saves.map((s) => ({ chosen: holds(s.config), view: card('save-' + s.id, s.name, holds(s.config), () => whole(s.config),
      <><p class="sm">{s.by_halos ? 'Kept by halOS before it changed them' : 'Saved by you'}, {ago(s.at).toLowerCase()}.</p>{differs(s.config)}</>, s.verdict, () => drop(s)) })),
    ...setups.map((s) => ({ chosen: before?.id === s.id, view: card('made-' + s.id, s.name, before?.id === s.id, () => choose(s.values),
      <><p class="sm">{s.about}</p><Lines values={s.values} known={known} />
        <p class="mut sm">{FROM[s.source.kind]}{s.source.url && <>: <a href={s.source.url} target="_blank" rel="noreferrer">{s.source.name}</a></>}. {s.source.note}{s.source.kind === 'halos' && 'Worked out from the settings, not measured.'}</p></>, s.verdict) })),
  ]
  // One row of cards at first, so the settings below stay within reach. The chosen one is always there.
  const shown = cards.filter((c, i) => all || i < 3 || c.chosen)
  const more = cards.length - shown.length
  return (
    <section class="pn c">
      <div class="r"><div class="grow"><h2>Setups</h2><p class="mut sm">Ways of running {data.model.name}. Choosing one fills in the settings below.</p></div>
        <button type="button" class="b" onClick={() => setOpen('save')}>Save these settings</button>
        {shareable && <><button type="button" class="b" onClick={() => setOpen('paste')}>Paste a setup</button><button type="button" class="b" onClick={() => setOpen('share')}>Share yours</button></>}</div>
      <div class="g3">{shown.map((c) => c.view)}</div>
      {(more > 0 || (all && cards.length > 3)) && <button type="button" class="b" aria-expanded={all} onClick={() => setAll(!all)}>{all ? 'Show fewer' : 'Show ' + more + ' more'}</button>}
      {open === 'save' && <SaveAs data={data} config={config} close={() => setOpen(null)} done={reload} />}
      {open === 'paste' && <Paste data={data} known={known} close={() => setOpen(null)} use={choose} />}
      {open === 'share' && <Share data={data} config={config} known={known} close={() => setOpen(null)} />}
    </section>
  )
}

function SaveAs({ data, config, close, done }: { data: EngineDetail; config: Config; close: () => void; done: () => void }) {
  const [name, setName] = useState('')
  const known = data.remembered.saves.find((s) => s.name.toLowerCase() === name.trim().toLowerCase())
  const run = async () => {
    await post(`/engines/${data.id}/saves`, { name, config })
    close()
    done()
    say('Saved as ' + name.trim())
  }
  return (
    <Dialog title="Save these settings" close={close}>
      <p>halOS keeps the settings in the form under a name, for {data.model!.name}. Saving changes nothing that runs now.</p>
      <Form ok={known ? 'Replace it' : 'Save'} busy="Saving" run={run} onCancel={close} disabled={!name.trim()}>
        <input class="in" aria-label="Name of this setup" placeholder="A name, such as Long conversations" maxLength={60} autocomplete="off" value={name} onInput={(e) => setName(e.currentTarget.value)} />
        {known && <p class="note wa">There is a saved setup of that name already. Saving replaces it.</p>}
        <p class="mut sm">Adapters are turned on and off on their own page, and aren’t part of it.</p>
      </Form>
    </Dialog>
  )
}

function Paste({ data, known, close, use }: { data: EngineDetail; known: Setting[]; close: () => void; use: (v: Values) => void }) {
  const [text, setText] = useState('')
  const r = readSetup(text, known, data.shareable)
  const n = Object.keys(r.values).length
  const other = (r.engine && r.engine !== data.id) || (r.model && r.model !== data.model_repo)
  return (
    <Dialog title="Paste a setup" close={close}>
      <p>Paste a setup that somebody shared, or lines such as <code class="mono">HALOGEN_KV_SLOTS=8</code> from a model card. Only settings halOS knows are taken.</p>
      <textarea class="in mono" rows={6} aria-label="Shared text" spellcheck={false} value={text} onInput={(e) => setText(e.currentTarget.value)} />
      {other && n > 0 && <p class="note wa">This was shared for {r.model || r.engine}, not for the model you use. It may not suit it.</p>}
      {n > 0 && <div><b>Will be set</b><Lines values={r.values} known={known} /></div>}
      {r.ignored.length > 0 && <p class="note wa">Left out: <span class="mono">{r.ignored.join(', ')}</span>. halOS sets these itself, or doesn’t take them from a setup.</p>}
      {text.trim() && !n && <p class="err">There is no setting in this that halOS can use.</p>}
      <div class="r end"><button type="button" class="b" onClick={close}>Cancel</button><button type="button" class="b p" disabled={!n} onClick={() => { close(); use(r.values) }}>Use these settings</button></div>
    </Dialog>
  )
}

function Share({ data, config, known, close }: { data: EngineDetail; config: Config; known: Setting[]; close: () => void }) {
  const settings = Object.fromEntries(Object.entries(config.values).filter(([k]) => data.shareable.includes(k)))
  const text = shareText({ engine: data.id, engine_version: data.version, model: data.model_repo ?? '', memory_gib: data.memory_gib, settings })
  const body = 'What I use it for:\n\nHow well it works:\n\n```json\n' + text + '\n```\n'
  return (
    <Dialog title="Share your setup" close={close}>
      {Object.keys(settings).length ? <>
        <p>This holds the settings below, the model, the engine’s version and how much memory the machine has. Nothing else.</p>
        <Lines values={settings} known={known} />
        <pre class="log" tabIndex={0}>{text}</pre>
        <p class="mut sm">A post on GitHub is public and needs an account there. Good setups can then be added to halOS.</p>
        <div class="r end"><button type="button" class="b" onClick={close}>Close</button><Copy text={text} />
          <a class="b p" target="_blank" rel="noreferrer" href={ISSUES + '?title=' + encodeURIComponent('Setup for ' + data.model!.name) + '&body=' + encodeURIComponent(body)}>Post it on GitHub</a></div>
      </> : <>
        <p>You use the recommended settings, so there is nothing to share yet. Change a setting first.</p>
        <div class="r end"><button type="button" class="b" onClick={close}>Close</button></div>
      </>}
    </Dialog>
  )
}
