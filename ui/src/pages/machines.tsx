// The other machines of a lead, and what a worker shows.
import { useState } from 'preact/hooks'
import { del, get, post, put, type Machine, type Models, type Pool, type Session, type Updates } from '../api'
import { Boundary } from '../boundary'
import { bytes } from '../format'
import { ask, say, setSession, useGet, useStore } from '../store'
import { Btn, Chip, Dialog, Field, Form, Toggle, Wait } from '../ui'

/** The session says whether the Machines page is there, so it is read again after a change. */
const again = async () => setSession(await get<Session>('/session'))

const STATES: Record<string, string> = { running: 'Ready', asleep: 'Asleep', starting: 'Starting', installing: 'Installing', stopped: 'Stopped', failed: 'Failed', not_set_up: 'Not set up' }

export function MachinesPage() {
  const { overview } = useStore()
  const { data, error, reload } = useGet<Pool>('/pool', '', 3000)
  const [adding, setAdding] = useState(false)
  const [open, setOpen] = useState('')
  if (!data) return <Wait error={error} retry={reload} />
  const engine = (id: string | null) => overview?.engines.find((e) => e.id === id)?.name ?? id
  const managed = data.workers.find((w) => w.id === open)
  return (
    <div class="flow">
      <section class="pn c">
        <div class="r"><h2 class="fill">Workers</h2><button type="button" class="b p" onClick={() => setAdding(true)}>Add a machine</button></div>
        <p class="mut">Apps and chat keep using this machine's address. A request goes to a machine that runs the model it asks for.</p>
      <p class="note">For advanced use: every prompt and reply passes through this machine, which can cost a little bandwidth. Giving each machine a fixed address in your router keeps them linked.</p>
        {!data.workers.length ? <p class="mut">No workers yet.</p> : <div class="rows">
          {data.workers.map((w) => <div key={w.id} class="r">
            <div class="fill">
              <b>{w.name}</b> <span class="mut sm">{w.address}</span>
              <div>{w.model ? w.model + ' · ' + engine(w.engine) : 'No model yet'}</div>
              <div class="mut sm">{!w.online ? 'Its model is not available until it is back. If this machine has a new address, allow it on that worker’s page. If the worker has one, give it under Manage.' : [w.requests ? w.requests + ' requests now' : 'idle', w.watts != null && Math.round(w.watts) + ' W', 'halOS ' + w.version].filter(Boolean).join(' · ')}</div>
            </div>
            {!w.online ? <Chip kind="er">No answer</Chip> : w.needs_update ? <Chip kind="wa">Needs an update</Chip> : <Chip kind={w.state === 'running' ? 'ok' : ''}>{STATES[w.state] ?? w.state}</Chip>}
            <button type="button" class="b" aria-label={'Manage ' + w.name} onClick={() => setOpen(w.id)}>Manage</button>
          </div>)}
        </div>}
      </section>
      {adding && <Add close={() => setAdding(false)} added={reload} />}
      {managed && <Manage w={managed} close={() => setOpen('')} removed={async () => { setOpen(''); await reload() }} />}
    </div>
  )
}

function Add(p: { close: () => void; added: () => unknown }) {
  const [address, setAddress] = useState('')
  const [code, setCode] = useState('')
  return (
    <Dialog title="Add a machine" close={p.close}>
      <p class="mut">On the other machine, open Settings, Other machines, and choose "Join another halOS". It shows its address and a code.</p>
      <Form ok="Add" busy="Adding" onCancel={p.close} run={async () => { await post('/pool/workers', { address, code }); say('Machine added'); await p.added(); p.close() }}>
        <Field label="Address of the other machine" value={address} set={setAddress} placeholder="192.168.1.20" focus />
        <Field label="Code it shows" value={code} set={setCode} />
      </Form>
    </Dialog>
  )
}

/** What a lead may do on a worker, through /api/pool/workers/{id}/do/. */
function Manage(p: { w: Machine; close: () => void; removed: () => unknown }) {
  const at = '/pool/workers/' + p.w.id
  const [address, setAddress] = useState(p.w.address)
  return (
    <Dialog title={p.w.name} close={p.close}>
      {!p.w.online && <p class="mut">It doesn't answer. You can still remove it.</p>}
      {/* The worker's own answers. One that can't be read must not take Remove with it. */}
      {p.w.online && <Boundary fallback={<p class="err" role="alert">{p.w.name} answers in a way this page can't read. You can still remove it.</p>}><Theirs w={p.w} /></Boundary>}
      {!p.w.online && <Form ok="Change address" run={async () => { await put(at, { address }); say('Found ' + p.w.name) }}>
        <Field label="Address" value={address} set={setAddress} help="Change it if your router gave the worker a new one. If the lead's own address changed, allow it on the worker's page instead." />
      </Form>}
      <div class="r end">
        <button type="button" class="b d" onClick={() => ask({ title: 'Remove ' + p.w.name + '?', text: 'It works on its own again, with its own users and keys.', ok: 'Remove', danger: true, run: async () => {
          const r = await del<{ not_told?: string }>(at)
          if (r.not_told) say(r.not_told + ' didn’t confirm. On its own page, under Settings, Other machines, press Leave.', true)
          await p.removed()
        } })}>Remove</button>
        <button type="button" class="b" onClick={p.close}>Close</button>
      </div>
    </Dialog>
  )
}

/** The worker's models, engine and halOS, as it tells them. */
function Theirs(p: { w: Machine }) {
  const on = (path: string) => '/pool/workers/' + p.w.id + '/do/' + path
  const { data: models, error, reload } = useGet<Models>(on('models'), p.w.state, 3000)
  const { data: updates, reload: checked } = useGet<Updates>(on('updates'), p.w.version, 10000)
  const use = async (engine: string, model: string) => { await post(on(`engines/${engine}/use`), { model }); say('Starting on ' + p.w.name) }
  const fetch = (catalog: string, repo: string, removed: boolean) => {
    const run = async () => {
      if (removed) await post(on('models/accept'), { repo })
      await post(on('models/download'), { catalog })
      await reload()
    }
    if (!removed) return run()
    // The worker names the model. It is accepted there, not here.
    ask({ title: 'Download to ' + p.w.name + '?', text: `${repo} on Hugging Face.`, ok: 'Accept and download', removed: repo, elsewhere: true, run })
  }
  const update = updates?.items.find((u) => u.id === 'halos' && u.available)
  return (
    <>
      {!models ? <Wait error={error} retry={reload} /> : <>
        <h3>Models on {p.w.name}</h3>
        {!models.installed.some((m) => m.kind === 'main') && <p class="mut">None yet.</p>}
        <div class="rows">
          {models.installed.filter((m) => m.kind === 'main').map((m) => <div key={m.id} class="r">
            <span class="fill">{m.name} <span class="mut sm">{bytes(m.size)}</span></span>
            {m.in_use ? <Chip kind="ok">Chosen</Chip> : m.engine && <Btn label={'Use ' + m.name} run={() => use(m.engine!, m.id)}>Use</Btn>}
            {!m.in_use && <button type="button" class="b d" aria-label={'Delete ' + m.name} onClick={() => ask({ title: 'Delete ' + m.name + ' on ' + p.w.name + '?', text: `This frees ${bytes(m.size)}.`, ok: 'Delete', danger: true, run: async () => { await del(on('models/' + encodeURIComponent(m.id))); await reload() } })}>Delete</button>}
          </div>)}
        </div>
        <h3>Download</h3>
        <div class="rows">
          {models.recommended.filter((m) => m.state === 'available' || m.state === 'downloading').map((m) => <div key={m.id} class="r">
            <span class="fill">{m.name} <span class="mut sm">{bytes(m.download)}</span></span>
            {m.state === 'downloading' ? <Chip kind="in2">Downloading</Chip> : m.terms ? <span class="mut sm">Accept its terms on that machine</span> : <Btn label={'Download ' + m.name} run={() => fetch(m.id, m.repo, m.refusals_removed)}>Download</Btn>}
          </div>)}
        </div>
        {p.w.engine && <div class="r">
          {p.w.state === 'stopped' || p.w.state === 'failed'
            ? <Btn run={() => post(on(`engines/${p.w.engine}/start`))}>Start the engine</Btn>
            : <Btn run={() => post(on(`engines/${p.w.engine}/stop`))}>Stop the engine</Btn>}
        </div>}
      </>}
      <h3>halOS</h3>
      <div class="r">
        <span class="fill">Version {p.w.version}{update && ', ' + update.available + ' is out'}</span>
        {update ? <Btn run={async () => { await post(on('updates/halos/install')); say(p.w.name + ' is updating') }}>Update</Btn>
          : <Btn run={async () => { await post(on('updates/check')); await checked() }}>Check for updates</Btn>}
        <button type="button" class="b" onClick={() => ask({ title: 'Restart ' + p.w.name + '?', text: 'Its models stop for a few minutes.', ok: 'Restart', run: () => post(on('system/power'), { action: 'restart' }) })}>Restart</button>
      </div>
    </>
  )
}

/** Under Settings: turn it on, or join a lead. */
export function PoolPanel() {
  const { session } = useStore()
  const { data, error, reload } = useGet<Pool>('/pool', '', 3000)
  if (!data) return <Wait error={error} retry={reload} />
  if (data.works_for || session!.user?.name !== 'halos_admin') return null
  if (data.nexus) return <Connected to={data.nexus} data={data} reload={reload} />
  return (
    <section class="pn c">
      <h2>Other machines</h2>
      <p class="mut">Advanced. Let this machine lead other halOS machines, follow one, or connect to halOS Nexus. Requests to a worker pass through the lead, which can cost a little bandwidth. halOS sets up its own firewall.</p>
      {data.code ? <>
        <p>{data.code_for_nexus ? 'In halOS Nexus' : 'On the lead'}, choose "Add a machine" and type this machine's address and this code.</p>
        <p class="mono" style={{ fontSize: '32px', letterSpacing: '6px' }} aria-label="Code">{data.code.slice(0, 3)} {data.code.slice(3)}</p>
        <p class="mut sm">It works for 10 minutes. {data.code_for_nexus ? 'Nexus then manages this machine: models, engines, updates and logs.' : 'The lead can then change the model here, update and restart this machine.'}</p>
        {data.code_for_nexus && <p class="note wa sm"><b>Before you connect to halOS Nexus:</b> only halos_admin will be able to sign in here. Other people and their paired apps are signed out, and API keys made here stop working, so programs must use the address of Nexus with a new key from there. Whoever connects it can copy its users and API keys into Nexus. Limits, chats and memories stay here. Nothing is deleted, and it all works again when you disconnect.</p>}
        <div class="r"><Btn run={async () => { await del('/pool/join'); await reload() }}>Cancel</Btn></div>
      </> : <>
        <div class="r nw"><div class="fill">Add other machines<div class="mut sm">Shows a Machines page.</div></div>
          <Toggle on={data.on} label="Add other machines" disabled={data.workers.length > 0} set={(on) => { put('/pool', { on }).then(reload).then(again).catch((e) => say((e as Error).message, true)) }} /></div>
        {!data.workers.length && <div class="r"><Btn run={async () => { await post('/pool/join'); await reload() }}>Join another halOS</Btn><Btn run={async () => { await post('/pool/join?for=nexus'); await reload() }}>Connect to halOS Nexus</Btn></div>}
      </>}
    </section>
  )
}

/** Under Settings, while halOS Nexus manages this machine. */
function Connected({ to, data, reload }: { to: string; data: Pool; reload: () => unknown }) {
  const [leaving, setLeaving] = useState(false)
  const [password, setPassword] = useState('')
  return (
    <section class="pn c">
      <h2>halOS Nexus</h2>
      <p class="mut">Connected to halOS Nexus on {to}. It can change the model here, and update and restart this machine. Only halos_admin can sign in here. Programs use the address of halOS Nexus, with keys made there. The users, keys, limits, chats and memories on this machine are set aside, not deleted: they work again when you disconnect. Nexus can copy the users and keys if its admin asks for that.</p>
      {data.closed && <p class="note">This machine is set to a network without internet. halOS’s updates, engines and engine files come through Nexus and are checked here as always. Copy models from the Library in Nexus. Let’s Encrypt and Folding@home are off.</p>}
      {data.new_address && <div class="note er" role="alert">
        <p>{to} now calls from {data.new_address} instead of {data.lead_address}, so this machine doesn't answer it. Allow it if your router gave it a new address.</p>
        <Btn run={async () => { await post('/pool/allow', { address: data.new_address }); await reload() }}>Allow {data.new_address}</Btn>
      </div>}
      <div class="r"><button type="button" class="b" onClick={() => setLeaving(true)}>Disconnect</button></div>
      {leaving && <Dialog title={'Disconnect from ' + to + '?'} close={() => setLeaving(false)}>
        <Form ok="Disconnect" danger onCancel={() => setLeaving(false)} run={async () => { await post('/pool/leave', { password }); setLeaving(false); await reload() }}>
          <Field label="halos_admin password of this machine" type="password" value={password} set={setPassword} auto="current-password" focus />
        </Form>
      </Dialog>}
    </section>
  )
}

/** On every page, and at sign-in, while halOS Nexus manages this machine. */
export function NexusNote() {
  const { session, overview } = useStore()
  const name = overview ? overview.nexus : session!.nexus
  if (name == null) return null
  return (
    <p class="managed" role="status">
      <b>This machine is managed by halOS Nexus{name && ' on ' + name}.</b> Only halos_admin can sign in here, and API keys made here are off.
      {!session!.user && ' Everyone else signs in at halOS Nexus.'}
      {session!.user?.name === 'halos_admin' && <> <a href="#/settings/machines">Disconnect</a></>}
    </p>
  )
}

/** On every page of a worker. */
export function WorkerNote({ lead }: { lead: string }) {
  const { data, reload } = useGet<Pool>('/pool', '', 5000)
  const [leaving, setLeaving] = useState(false)
  const [password, setPassword] = useState('')
  return (
    <section class="pn c">
      <h2>This machine works for {lead}</h2>
      <p class="mut">Users, keys, limits and chats are on the lead. Apps can't use models here until this machine leaves.</p>
      {data?.new_address && <div class="note er" role="alert">
        <p>{lead} now calls from {data.new_address} instead of {data.lead_address}, so this machine doesn't answer it. Allow it if your router gave {lead} a new address.</p>
        <Btn run={async () => { await post('/pool/allow', { address: data.new_address }); await reload() }}>Allow {data.new_address}</Btn>
      </div>}
      <div class="r"><button type="button" class="b" onClick={() => setLeaving(true)}>Leave</button></div>
      {leaving && <Dialog title={'Leave ' + lead + '?'} close={() => setLeaving(false)}>
        <Form ok="Leave" danger onCancel={() => setLeaving(false)} run={async () => { await post('/pool/leave', { password }); setLeaving(false); await again() }}>
          <Field label="halos_admin password of this machine" type="password" value={password} set={setPassword} auto="current-password" focus />
        </Form>
      </Dialog>}
    </section>
  )
}
