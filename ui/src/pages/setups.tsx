// The ready-made setups above an engine's settings, with pasting and sharing one.
import { useState } from 'preact/hooks'
import type { Config, EngineDetail, Setting, Setup } from '../api'
import { num } from '../format'
import { say } from '../store'
import { Chip, Copy, Dialog } from '../ui'
import { inUse, readSetup, shareText, withSetup, type Values } from '../setups'

const FROM = { engine: 'From the engine’s makers', model: 'From the model’s maker', user: 'Shared by a user', halos: 'halOS suggestion' }
const FIT = { fits: ['ok', 'Fits'], tight: ['wa', 'Tight'], too_big: ['er', 'Too big for this machine'] } as const
const ISSUES = 'https://github.com/n4berius/halOS/issues/new'

const word = (s: Setting, v: string) => s.kind === 'toggle' ? (v === '1' ? 'on' : 'off') : s.choices.find((c) => c.value === v)?.label ?? (/^\d{4,}$/.test(v) ? num(Number(v)) : v)

function Lines({ values, known }: { values: Values; known: Setting[] }) {
  return <ul class="sm changes">{Object.entries(values).map(([k, v]) => { const s = known.find((x) => x.key === k); return <li key={k} title={k}>{s ? s.label + ': ' + word(s, v) : k + '=' + v}</li> })}</ul>
}

export function Setups({ data, config, known, edit }: { data: EngineDetail; config: Config; known: Setting[]; edit: (c: Partial<Config>) => void }) {
  const [open, setOpen] = useState<'paste' | 'share' | null>(null)
  const [all, setAll] = useState(false)
  // An engine without a list of settings that may be shared has nothing to offer here.
  if (!data.model || !data.shareable.length) return null
  const { sizing, setups } = data
  const before = setups.find((s) => inUse(config.values, s.values, sizing, known))
  const choose = (values: Values) => {
    edit({ values: withSetup(config.values, values, [...sizing, ...Object.keys(before?.values ?? {})], known) })
    say('The settings below have changed. Nothing is applied until you choose ' + (data.state === 'stopped' || data.state === 'failed' ? 'Save.' : 'Restart and apply.'))
  }
  const recommended = sizing.every((k) => config.values[k] === undefined) && !before
  // One row of cards at first, so the settings below stay within reach. The chosen one is always there.
  const shown = setups.filter((s, i) => all || i < 2 || s.id === before?.id)
  const more = setups.length - shown.length
  const card = (s: Setup | null) => {
    const used = s ? before?.id === s.id : recommended
    const name = s?.name ?? 'Recommended'
    return (
      <div key={s?.id ?? ''} class={'setup' + (used ? ' used' : '')}>
        <div class="r" style={{ gap: '4px 10px' }}><h3 class="grow" style={{ flexBasis: '140px' }}>{name}</h3>{s && <Chip kind={FIT[s.verdict][0]}>{FIT[s.verdict][1]}</Chip>}</div>
        <p class="sm">{s?.about ?? 'What halOS chose for this model on this machine.'}</p>
        {s && <Lines values={s.values} known={known} />}
        {s && <p class="mut sm">{FROM[s.source.kind]}{s.source.url && <>: <a href={s.source.url} target="_blank" rel="noreferrer">{s.source.name}</a></>}. {s.source.note}{s.source.kind === 'halos' && 'Worked out from the settings, not measured.'}</p>}
        <span class="sp" />
        {used ? <Chip kind="in2">Chosen</Chip> : <button type="button" class="b" aria-label={'Use the setup ' + name} onClick={() => choose(s?.values ?? {})}>Use this</button>}
      </div>
    )
  }
  return (
    <section class="pn c">
      <div class="r"><div class="grow"><h2>Ready-made setups</h2><p class="mut sm">For different ways of using {data.model.name}. You can change every value afterward.</p></div>
        <button type="button" class="b" onClick={() => setOpen('paste')}>Paste a setup</button><button type="button" class="b" onClick={() => setOpen('share')}>Share yours</button></div>
      {setups.length > 0 ? <div class="g3">{card(null)}{shown.map(card)}</div> : <p class="mut sm">halOS has none for this model yet. You can paste one that somebody shared.</p>}
      {(more > 0 || (all && setups.length > 2)) && <button type="button" class="b" aria-expanded={all} onClick={() => setAll(!all)}>{all ? 'Show fewer' : 'Show ' + more + ' more'}</button>}
      {open === 'paste' && <Paste data={data} known={known} close={() => setOpen(null)} use={choose} />}
      {open === 'share' && <Share data={data} config={config} known={known} close={() => setOpen(null)} />}
    </section>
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
