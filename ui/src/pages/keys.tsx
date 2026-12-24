// Creating, showing once and revoking API keys and service tokens.
import { useState } from 'preact/hooks'
import { del, post, put, type Key, type Limit, type UsedLimit, type User } from '../api'
import { ago, date, duration, tokens } from '../format'
import { ask, isAdmin } from '../store'
import { Bar, Chip, Copy, Dialog, Field, Form } from '../ui'

export const SCOPES: Record<Key['scope'], string> = { all: 'Models and metrics', models: 'Models only', metrics: 'Metrics only' }

const DAY = 86400
const LIVES: [string, string][] = [['', 'Never'], ['7', 'In 7 days'], ['30', 'In 30 days'], ['90', 'In 90 days'], ['365', 'In a year'], ['day', 'On a day you choose']]
/** For a date field: this day where the person is. */
const field = (t: number) => { const d = new Date(t * 1000); return [d.getFullYear(), String(d.getMonth() + 1).padStart(2, '0'), String(d.getDate()).padStart(2, '0')].join('-') }

function Expires({ at }: { at: number | null }) {
  if (!at) return <>Never</>
  const left = at - Date.now() / 1000
  if (left <= 0) return <Chip kind="er">Expired</Chip>
  return left < 3 * DAY ? <Chip kind="wa">In {duration(left)}</Chip> : <>{date(at)}</>
}

const EVERY: [string, string][] = [['', 'No limit'], ['day', 'A day'], ['month', 'A month'], ['total', 'Once and for all']]
export interface LimitForm { every: '' | Limit['every']; tokens: string }
export const toForm = (l: Limit | null | undefined): LimitForm => ({ every: l?.every ?? '', tokens: l ? String(l.tokens) : '' })
export const fromForm = (f: LimitForm): Limit | null => (f.every ? { every: f.every, tokens: Math.round(Number(f.tokens)) } : null)

export function LimitFields({ form, set, help }: { form: LimitForm; set: (f: LimitForm) => void; help: string }) {
  const n = Number(form.tokens)
  return <>
    <label class="f">Token limit<select class="in" value={form.every} onChange={(e) => set({ ...form, every: e.currentTarget.value as LimitForm['every'] })}>{EVERY.map(([v, name]) => <option key={v} value={v}>{name}</option>)}</select><span class="mut sm">{help}</span></label>
    {form.every && <label class="f">Most tokens<input class="in" type="number" inputMode="numeric" required min={1} max={1e15} step={1} placeholder="1000000" value={form.tokens} onInput={(e) => set({ ...form, tokens: e.currentTarget.value })} />
      <span class="mut sm">{n >= 1 ? `${tokens(n)} tokens, about ${tokens(Math.round(n * 0.75))} words. ` : ''}Input and output count together. A chat counts from its start again with every message.</span></label>}
  </>
}

/** How much of a limit is used. */
export function LimitUse({ limit }: { limit: UsedLimit | null }) {
  if (!limit) return <span class="mut">None</span>
  const part = limit.used / limit.tokens
  const when = limit.every === 'day' ? 'today' : limit.every === 'month' ? 'this month' : 'in total'
  return (
    <div class="c" style={{ gap: '4px', minWidth: '130px' }}>
      <span class="sm">{tokens(limit.used)} of {tokens(limit.tokens)} {when}</span>
      <Bar part={Math.min(1, part)} label={'Used ' + when} />
      {part >= 1 && <span><Chip kind="er">Used up</Chip>{limit.resets && <span class="mut sm"> Starts again in {duration(limit.resets - Date.now() / 1000)}</span>}</span>}
    </div>
  )
}

export function ChangeLimit({ k, close, saved }: { k: Key; close: () => void; saved: () => void }) {
  const [form, setForm] = useState(toForm(k.limit))
  return (
    <Dialog title={'Token limit of ' + k.name} close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => { await put('/keys/' + encodeURIComponent(k.id), { limit: fromForm(form) }); saved(); close() }}>
        <LimitFields form={form} set={setForm} help="When it is reached, the app gets an error that says so. An answer that is being written goes on to its end." />
      </Form>
    </Dialog>
  )
}

export function NewKey({ kind, users, close, made, name: first = '', got }: { kind: Key['kind']; users?: User[]; close: () => void; made: () => void; name?: string; got?: (secret: string) => void /* takes the secret instead of this dialog */ }) {
  const [name, setName] = useState(first)
  const [owner, setOwner] = useState('')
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
        const r = await post<{ secret: string }>('/keys', { name: name.trim(), kind, ...(owner && { owner }), ...(kind === 'service' && { scope }), ...(expires && { expires }), ...(scope !== 'metrics' && { limit: fromForm(limit) }) })
        made()
        if (got) { got(r.secret); return close() }
        setSecret(r.secret)
      }}>
        <Field label="Name" value={name} set={setName} placeholder={kind === 'user' ? 'Office laptop' : 'LiteLLM proxy'} focus />
        {kind === 'user' && users && <label class="f">Owner<select class="in" value={owner} onChange={(e) => setOwner(e.currentTarget.value)}><option value="">Me</option>{users.map((u) => <option key={u.name} value={u.name}>{u.name}</option>)}</select><span class="mut sm">Use counts toward this person.</span></label>}
        {kind === 'service' && <label class="f">Can use<select class="in" value={scope} onChange={(e) => setScope(e.currentTarget.value as Key['scope'])}>{(['models', 'metrics', 'all'] as const).map((x) => <option key={x} value={x}>{SCOPES[x]}</option>)}</select></label>}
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
  if (!keys.length) return <p class="mut">{service ? 'No service tokens yet.' : 'No API keys yet. Create one for each app or device you want to connect.'}</p>
  return (
    <><div class="tw"><table class="t cards">
      <thead><tr><th scope="col">Name</th>{owners && <th scope="col">Owner</th>}{service && <th scope="col">Can use</th>}<th scope="col">{service ? 'Token' : 'Key'}</th><th scope="col">Tokens this month</th><th scope="col">Limit</th><th scope="col">Last used</th><th scope="col">Expires</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
      <tbody>{keys.map((k) => (
        <tr key={k.id}><th scope="row">{k.name}</th>{owners && <td data-l="Owner">{k.owner}</td>}{service && <td data-l="Can use">{SCOPES[k.scope]}</td>}<td data-l={service ? 'Token' : 'Key'}><span class="mono">{k.hint}</span></td><td data-l="Tokens this month">{tokens(k.tokens_month)}</td><td data-l="Limit"><LimitUse limit={k.limit} /></td><td data-l="Last used">{ago(k.last_used)}</td><td data-l="Expires"><Expires at={k.expires} /></td>
          <td><div class="r nw">{isAdmin() && k.scope !== 'metrics' && <button type="button" class="b" aria-label={'Limit of ' + k.name} onClick={() => setEdit(k)}>Limit</button>}{!isAdmin() && k.limit_by_admin ? <span class="mut sm">Only an admin can revoke it</span> : <button type="button" class="b d" aria-label={'Revoke ' + k.name} onClick={() => ask({ title: 'Revoke ' + k.name + '?', text: 'Anything that uses it stops working right away. This cannot be undone.', ok: 'Revoke', danger: true, run: async () => { await del('/keys/' + encodeURIComponent(k.id)); changed() } })}>Revoke</button>}</div></td></tr>
      ))}</tbody>
    </table></div>
    {edit && <ChangeLimit k={edit} close={() => setEdit(null)} saved={changed} />}</>
  )
}
