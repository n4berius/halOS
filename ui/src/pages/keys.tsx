// Creating, showing once and revoking API keys and service tokens.
import { useState } from 'preact/hooks'
import { del, post, put, type Key, type MemoryAccess, type User } from '../api'
import { ago, date, duration, tokens } from '../format'
import { Cost } from '../money'
import { ask, isAdmin, useStore } from '../store'
import { Empty, Chip, Copy, Dialog, Field, Form } from '../ui'
import { LimitFields, LimitUse, fromForm, toForm } from './limits'

export const SCOPES: Record<Key['scope'], string> = { all: 'Models and metrics', models: 'Models only', metrics: 'Metrics only' }

const DAY = 86400
const MEMORIES: Record<MemoryAccess, string> = { none: 'No access', read: 'Read only', write: 'Read and write' }
const LIVES: [string, string][] = [['', 'Never'], ['7', 'In 7 days'], ['30', 'In 30 days'], ['90', 'In 90 days'], ['365', 'In a year'], ['day', 'On a day you choose']]
/** For a date field: this day where the person is. */
const field = (t: number) => { const d = new Date(t * 1000); return [d.getFullYear(), String(d.getMonth() + 1).padStart(2, '0'), String(d.getDate()).padStart(2, '0')].join('-') }

function Expires({ at }: { at: number | null }) {
  if (!at) return <>Never</>
  const left = at - Date.now() / 1000
  if (left <= 0) return <Chip kind="er">Expired</Chip>
  return left < 3 * DAY ? <Chip kind="wa">In {duration(left)}</Chip> : <>{date(at)}</>
}

export function ChangeLimit({ k, close, saved }: { k: Key; close: () => void; saved: () => void }) {
  const [form, setForm] = useState(toForm(k.limit))
  return (
    <Dialog title={'Limit of ' + k.name} close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => { await put('/keys/' + encodeURIComponent(k.id), { limit: await fromForm(form) }); saved(); close() }}>
        <LimitFields form={form} set={setForm} help="When it is used up, the app gets an error that says so. An answer that is being written goes on to its end." />
      </Form>
    </Dialog>
  )
}

export function NewKey({ kind, users, close, made, name: first = '', memory: asked = 'none', web: askedWeb = false, docs: askedDocs = false, got }: { docs?: boolean; web?: boolean; memory?: MemoryAccess; kind: Key['kind']; users?: User[]; close: () => void; made: () => void; name?: string; got?: (secret: string) => void /* takes the secret instead of this dialog */ }) {
  const [name, setName] = useState(first)
  const [owner, setOwner] = useState('')
  const [memory, setMemory] = useState<MemoryAccess>(asked)
  const [web, setWeb] = useState(askedWeb)
  const [docs, setDocs] = useState(askedDocs)
  const me = useStore().session!.user!.name
  // Only the person themselves can let a key at their memories.
  const mine = kind === 'user' && (!owner || owner === me)
  // Only an admin gives the web to a key.
  const mayWeb = kind === 'user' && isAdmin()
  const [scope, setScope] = useState<Key['scope']>('models')
  const [life, setLife] = useState('')
  const [day, setDay] = useState('')
  const [secret, setSecret] = useState('')
  const [limit, setLimit] = useState(toForm(null))
  const word = kind === 'user' ? 'API key' : 'service token'
  if (secret) return (
    <Dialog title={'Copy your ' + word + ' now'} close={close}>
      <p class="mut">This is the only time halOS shows it. If you lose it, revoke it and create another one.</p>
      <code class="mono box">{secret}</code>
      <div class="r end"><Copy text={secret} /><button type="button" class="b p" onClick={close}>I saved it</button></div>
    </Dialog>
  )
  return (
    <Dialog title={kind === 'user' ? 'Create an API key' : 'Create a service token'} close={close}>
      <p class="mut">{kind === 'user' ? 'Give it the name of the app or device that will use it.' : 'For a proxy or another service, not for a person.'}</p>
      <Form ok="Create" onCancel={close} run={async () => {
        // A chosen day still counts, up to its end.
        const expires = life === 'day' ? Math.floor(new Date(day + 'T23:59:59').getTime() / 1000) : life ? Math.floor(Date.now() / 1000) + Number(life) * DAY : null
        const r = await post<{ secret: string }>('/keys', { name: name.trim(), kind, ...(owner && { owner }), ...(kind === 'service' && { scope }), ...(expires && { expires }), ...(mine && memory !== 'none' && { memory }), ...(mayWeb && web && { web }), ...(mayWeb && docs && { docs }), ...(scope !== 'metrics' && { limit: await fromForm(limit) }) })
        made()
        if (got) { got(r.secret); return close() }
        setSecret(r.secret)
      }}>
        <Field label="Name" value={name} set={setName} placeholder={kind === 'user' ? 'Office laptop' : 'LiteLLM proxy'} focus />
        {kind === 'user' && users && <label class="f">Owner<select class="in" value={owner} onChange={(e) => setOwner(e.currentTarget.value)}><option value="">Me</option>{users.map((u) => <option key={u.name} value={u.name}>{u.name}</option>)}</select><span class="mut sm">Use counts toward this person.</span></label>}
        {kind === 'service' && <label class="f">Can use<select class="in" value={scope} onChange={(e) => setScope(e.currentTarget.value as Key['scope'])}>{(['models', 'metrics', 'all'] as const).map((x) => <option key={x} value={x}>{SCOPES[x]}</option>)}</select></label>}
        {mine && <label class="f">Memories<select class="in" value={memory} onChange={(e) => setMemory(e.currentTarget.value as MemoryAccess)}>{(Object.keys(MEMORIES) as MemoryAccess[]).map((x) => <option key={x} value={x}>{MEMORIES[x]}</option>)}</select><span class="mut sm">What your apps remember for you. Only give it to apps you trust.</span></label>}
        {mayWeb && <label class="f">Web<select class="in" value={web ? 'read' : 'none'} onChange={(e) => setWeb(e.currentTarget.value === 'read')}><option value="none">No access</option><option value="read">Search and read</option></select><span class="mut sm">Lets the app search the web and read pages.</span></label>}
        {mayWeb && <label class="f">Library docs<select class="in" value={docs ? 'read' : 'none'} onChange={(e) => setDocs(e.currentTarget.value === 'read')}><option value="none">No access</option><option value="read">Look things up</option></select><span class="mut sm">Lets the app search the documentation kept here.</span></label>}
        {mayWeb && web && mine && memory !== 'none' && <p class="note wa">A page can ask the app to send what it remembers to another address, or to save something false. Use a separate key if you can.</p>}
        <label class="f">Stops working<select class="in" value={life} onChange={(e) => setLife(e.currentTarget.value)}>{LIVES.map(([v, name]) => <option key={v} value={v}>{name}</option>)}</select><span class="mut sm">Can’t be changed later. Create a new one instead.</span></label>
        {life === 'day' && <label class="f">Last day<input class="in" type="date" required min={field(Date.now() / 1000)} value={day} onInput={(e) => setDay(e.currentTarget.value)} /></label>}
        {scope !== 'metrics' && <LimitFields form={limit} set={setLimit} help={isAdmin() ? 'You can change it later.' : 'Only an admin can change it later.'} />}
      </Form>
    </Dialog>
  )
}

export function KeyTable({ keys, kind, changed }: { keys: Key[]; kind: Key['kind']; changed: () => void }) {
  const service = kind === 'service'
  const owners = isAdmin() && !service
  const [edit, setEdit] = useState<Key | null>(null)
  if (!keys.length) return <Empty title={service ? 'No service tokens yet' : 'No API keys yet'} icon="M8 15a4 4 0 100-8 4 4 0 000 8zM12 11h9M18 11v4">
    <p class="mut">{service ? 'A service token lets a program on your network use halOS without a person’s account.' : 'Create one for each app or device you want to connect.'}</p></Empty>
  return (
    <><div class="tw"><table class="t cards">
      <thead><tr><th scope="col">Name</th>{owners && <th scope="col">Owner</th>}{service && <th scope="col">Can use</th>}<th scope="col">{service ? 'Token' : 'Key'}</th><th scope="col">Tokens this month</th><th scope="col">Limit</th><th scope="col">Last used</th><th scope="col">Expires</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
      <tbody>{keys.map((k) => (
        <tr key={k.id}><th scope="row">{k.name}{k.memory && k.memory !== 'none' && <span class="mut sm" style={{ display: 'block', fontWeight: 400 }}>{k.memory === 'write' ? 'Reads and adds memories' : 'Reads memories'}</span>}{k.web && <span class="mut sm" style={{ display: 'block', fontWeight: 400 }}>Uses the web</span>}{k.docs && <span class="mut sm" style={{ display: 'block', fontWeight: 400 }}>Reads library docs</span>}</th>{owners && <td data-l="Owner">{k.owner}</td>}{service && <td data-l="Can use">{SCOPES[k.scope]}</td>}<td data-l={service ? 'Token' : 'Key'}><span class="mono">{k.hint}</span></td><td data-l="Tokens this month">{tokens(k.tokens_month)}<Cost micro={k.cost_month} /></td><td data-l="Limit"><LimitUse limit={k.limit} /></td><td data-l="Last used">{ago(k.last_used)}</td><td data-l="Expires"><Expires at={k.expires} /></td>
          <td><div class="r nw">{isAdmin() && k.scope !== 'metrics' && <button type="button" class="b" aria-label={'Limit of ' + k.name} onClick={() => setEdit(k)}>Limit</button>}{!isAdmin() && k.limit_by_admin ? <span class="mut sm">Only an admin can revoke it</span> : <button type="button" class="b d" aria-label={'Revoke ' + k.name} onClick={() => ask({ title: 'Revoke ' + k.name + '?', text: 'Anything that uses it stops working right away. This cannot be undone.', ok: 'Revoke', danger: true, run: async () => { await del('/keys/' + encodeURIComponent(k.id)); changed() } })}>Revoke</button>}</div></td></tr>
      ))}</tbody>
    </table></div>
    {edit && <ChangeLimit k={edit} close={() => setEdit(null)} saved={changed} />}</>
  )
}
