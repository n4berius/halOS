// Library docs for apps: the admin's settings, and the steps to connect an app. See
// crates/halosd/src/addons/docs.rs.
import { useState } from 'preact/hooks'
import { del, post, put, type DocsFrom, type DocsInfo } from '../api'
import { ago, bytes } from '../format'
import { isAdmin, say, useGet } from '../store'
import { CodeBox, Btn, Copy, Dialog, Field, Form, Tabs, Toggle, Wait } from '../ui'
import { NewKey } from './keys'
import { APPS, FILES } from './memories'

const FROM: [DocsFrom, string, string, string][] = [
  ['npm', 'JavaScript package (npm)', 'Package name', 'express'],
  ['pypi', 'Python package (PyPI)', 'Package name', 'fastapi'],
  ['crates', 'Rust package (crates.io)', 'Package name', 'tokio'],
  ['github', 'Project on GitHub', 'Owner and name, or the address', 'reactjs/react.dev'],
  ['link', 'One text file on the web', 'Address', 'https://example.org/llms-full.txt'],
]

export function DocsPanel() {
  const { data, error, reload } = useGet<DocsInfo>('/docs', '', 3000)
  if (!data?.libraries) return <Wait error={error} retry={reload} />
  return <Panel data={data} reload={reload} />
}

function Panel({ data, reload }: { data: DocsInfo; reload: () => void }) {
  const [adding, setAdding] = useState(false)
  const [limit, setLimit] = useState(String(data.limit_gb))
  const save = async (change: Partial<DocsInfo>) => {
    const { on, limit_gb, weekly } = { ...data, ...change }
    await put('/docs', { on, limit_gb, weekly })
    reload()
    say('Saved')
  }
  const flip = (change: Partial<DocsInfo>) => { save(change).catch(() => say('halOS didn’t save that. Try again.', true)) }
  return (
    <>
      <section class="pn c">
        <div><h2>Library docs</h2><p class="mut" style={{ marginTop: '4px' }}>Your agents look up how a library works from a copy on this machine. A search doesn’t leave it.</p></div>
        <div class="set"><div>Library docs for apps<div class="mut sm">Only for keys you allow it for.</div></div><Toggle on={data.on} label="Library docs for apps" set={(on) => flip({ on })} /></div>
        {data.on && <p class="mut sm">Next: add a library, then <a href="#/connect/docs">connect an app</a>.</p>}
      </section>
      {data.asked.length > 0 && <section class="pn c">
        <h2>Asked for by your agents</h2>
        {data.asked.map((a) => <div class="set" key={a.id}>
          <div style={{ overflowWrap: 'anywhere' }}>{a.what} {a.version}<div class="mut sm">{a.by} asked. {FROM.find((f) => f[0] === a.from)![1]}.</div></div>
          <div class="r"><Btn kind="p" run={() => post('/docs/asked/' + a.id, { get: true }).then(reload)}>Get it</Btn><Btn run={() => post('/docs/asked/' + a.id, { get: false }).then(reload)}>No</Btn></div>
        </div>)}
      </section>}
      <section class="pn c">
        <h2>On this machine</h2>
        {data.jobs.map((j) => <p key={j.name + ' ' + j.version} class={j.error ? 'note wa' : 'note'} role="status" style={{ overflowWrap: 'anywhere' }}>
          {j.error ? <><b>{j.name} {j.version}</b> didn’t arrive. {j.error}</> : <>Getting <b>{j.name} {j.version}</b>. A large one takes a few minutes.</>}
        </p>)}
        {data.libraries.map((l) => <div class="set" key={l.id}>
          <div style={{ overflowWrap: 'anywhere' }}>{l.name} {l.version}<div class="mut sm">{bytes(l.bytes)} · Licence: {l.licence} · checked {ago(l.checked)} · <a href={l.address} target="_blank" rel="noreferrer">Source</a></div></div>
          <Btn kind="d" busy="Removing" run={() => del('/docs/libraries/' + l.id).then(reload)}>Remove</Btn>
        </div>)}
        {data.jobs.some((j) => j.error) && <div class="r"><Btn run={() => del('/docs/failed').then(reload)}>Dismiss</Btn></div>}
        {!data.libraries.length && !data.jobs.length && <p class="mut">No library yet.</p>}
        <div class="r">
          <button type="button" class="b p" onClick={() => setAdding(true)}>Add a library</button>
          {data.libraries.length > 0 && <Btn run={() => post('/docs/check', {}).then(() => say('Looking for newer docs'))}>Check for updates</Btn>}
        </div>
        <div class="set"><div>Look for updates every week<div class="mut sm">Off, halOS looks only when you press the button.</div></div><Toggle on={data.weekly} label="Look for updates every week" set={(weekly) => flip({ weekly })} /></div>
      </section>
      <section class="pn c">
        <h2>Space</h2>
        <p style={{ margin: 0 }}>{bytes(data.used)} of {data.limit_gb} GB of text.</p>
        <Form ok="Save" busy="Saving" run={() => save({ limit_gb: Number(limit) })}>
          <label class="f">Most space for library docs, in GB<input class="in" type="number" min={1} max={100} required value={limit} onInput={(e) => setLimit(e.currentTarget.value)} /><span class="mut sm">The search index takes some room on top.</span></label>
        </Form>
      </section>
      {adding && <Add close={() => setAdding(false)} added={reload} />}
    </>
  )
}

function Add({ close, added }: { close: () => void; added: () => void }) {
  const [from, setFrom] = useState<DocsFrom>('npm')
  const [what, setWhat] = useState('')
  const [version, setVersion] = useState('')
  const [folder, setFolder] = useState('')
  const [, , label, example] = FROM.find((f) => f[0] === from)!
  return (
    <Dialog title="Add a library" close={close}>
      <Form ok="Get it" busy="Asking" onCancel={close} run={async () => {
        await post('/docs/libraries', { from, what: what.trim(), version: version.trim(), folder: from === 'link' ? '' : folder.trim() })
        added()
        close()
      }}>
        <label class="f">What it is<select class="in" value={from} onChange={(e) => setFrom(e.currentTarget.value as DocsFrom)}>{FROM.map((f) => <option key={f[0]} value={f[0]}>{f[1]}</option>)}</select></label>
        <Field label={label} value={what} set={setWhat} placeholder={example} focus />
        <Field label="Version" value={version} set={setVersion} placeholder="The newest" required={false} />
        {from !== 'link' && <Field label="Only this folder" value={folder} set={setFolder} placeholder="All of it" required={false} help="Some projects keep their docs in a project of their own, such as reactjs/react.dev for React." />}
      </Form>
    </Dialog>
  )
}

const HINT = 'Before you use a library, find the version this project uses and search halos-docs for it.'

export function ConnectDocs({ app }: { app: string }) {
  const at = location.origin
  const admin = isAdmin()
  const { data, error, reload } = useGet<DocsInfo>('/docs', '', 10000)
  const [making, setMaking] = useState(false)
  const [made, setMade] = useState('')
  const [id, name, code, where] = APPS.find((a) => a[0] === app) ?? APPS[0]
  // The same address as for memories. A name of its own, so that both can be there.
  const text = code(at, made || 'YOUR_KEY').replaceAll('halos-memory', 'halos-docs')
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <>
      <p class="mut lead">Let your agents look up the documentation kept on this machine, so their code fits the version you use.</p>
      {!data.on && <p class="note wa">Library docs are off. {admin ? <a href="#/settings/docs">Turn them on in Settings</a> : 'Ask an admin to turn them on.'}</p>}
      <section class="pn c">
        <h2>1. Get a key for library docs</h2>
        {admin ? <>
          <p class="mut">In the new key, set Library docs to “Look things up”.</p>
          <div class="r"><button type="button" class="b p" onClick={() => setMaking(true)}>Make a key</button><a class="b" href="#/settings/docs">Choose libraries</a></div>
          {made && <p class="note sm">Made now, and filled in below. halOS shows it only until you leave this page.</p>}
        </> : <p class="mut">An admin has to make it for you, under Users and keys.</p>}
      </section>
      <Tabs base="/connect/docs" now={id} label="Apps" items={APPS.map((a) => [a[0], a[1]] as [string, string])} />
      <section class="pn c guide">
        <h2>2. Add it to {name}</h2>
        <p class="mut">{where}</p>
        <CodeBox name={FILES[id] ?? 'Add this'} text={text} />
        <h2>3. Tell it to use them</h2>
        <p class="mut">Put this line in the app’s instructions file, such as AGENTS.md or CLAUDE.md.</p>
        <p class="note">{HINT}</p><Copy text={HINT} />
      </section>
      {making && <NewKey kind="user" docs close={() => setMaking(false)} made={() => {}} got={setMade} />}
    </>
  )
}
