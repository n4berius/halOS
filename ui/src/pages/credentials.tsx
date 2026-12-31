import { useState } from 'preact/hooks'
import { del, post, put, type Invite, type Key, type Role, type User } from '../api'
import { ago, tokens } from '../format'
import { ask, say, useGet } from '../store'
import { Chip, Dialog, Field, Form, Tabs, Wait } from '../ui'
import { Room } from './memories'
import { HuggingFace } from './huggingface'
import { InviteDialog, Invites } from './invites'
import { KeyTable, NewKey } from './keys'
import { LimitFields, LimitUse, Presets, fromForm, toForm } from './limits'

export function Credentials({ sub }: { sub: string[] }) {
  const tab = ['users', 'keys', 'tokens', 'limits', 'huggingface'].includes(sub[0]) ? sub[0] : 'users'
  return (
    <>
      <Tabs base="/credentials" now={tab} label="Credentials sections" items={[['users', 'Users'], ['keys', 'API keys'], ['tokens', 'Service tokens'], ['limits', 'Limits'], ['huggingface', 'Hugging Face']]} />
      {tab === 'users' ? <Users /> : tab === 'limits' ? <><Room /><Presets /></> : tab === 'huggingface' ? <HuggingFace /> : <Keys key={tab} kind={tab === 'keys' ? 'user' : 'service'} />}
    </>
  )
}

function Users() {
  const { data, error, reload } = useGet<User[]>('/users')
  const [edit, setEdit] = useState<User | 'new' | null>(null)
  const [inviting, setInviting] = useState(false)
  // Who used a link shows up among the users, so both are read again.
  const invites = useGet<Invite[]>('/invites', data?.length)
  if (!data) return <Wait error={error} retry={reload} />
  const remove = (u: User) => ask({ title: 'Remove ' + u.name + '?', text: 'They are signed out, their API keys stop working, and their chats and artifacts are deleted. This cannot be undone.', ok: 'Remove', danger: true, run: async () => { await del('/users/' + encodeURIComponent(u.name)); reload() } })
  const unlock = (u: User) => ask({ title: 'Remove the passkeys and authenticator app of ' + u.name + '?', text: 'For when they lost their phone or key. They are signed out, and their password alone opens the account again. If they forgot it too, set a new one under Change.', ok: 'Remove', danger: true, run: async () => { await del('/users/' + encodeURIComponent(u.name) + '/factors'); say('Removed'); reload() } })
  return (
    <>
    <section class="pn c" data-tour="users">
      <div class="r"><p class="mut grow">Admins manage the machine. Users can chat, make their own keys and see their own use.</p><button type="button" class="b" onClick={() => setEdit('new')}>Add a user</button><button type="button" class="b p" onClick={() => setInviting(true)}>Invite someone</button></div>
      <div class="tw"><table class="t cards">
        <thead><tr><th scope="col">Name</th><th scope="col">Role</th><th scope="col">Sign-in</th><th scope="col">Tokens this month</th><th scope="col">Limit</th><th scope="col">Last sign-in</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
        <tbody>{data.map((u) => (
          <tr key={u.name}><th scope="row">{u.name}</th><td data-l="Role"><Chip kind={u.role === 'admin' ? 'in2' : ''}>{u.main ? 'Main admin' : u.role === 'admin' ? 'Admin' : 'User'}</Chip></td><td data-l="Sign-in">{[u.passkeys > 0 && 'Passkey', u.totp && 'Code'].filter(Boolean).join(', ') || 'Password'}</td><td data-l="Tokens this month">{tokens(u.tokens_month)}</td><td data-l="Limit"><LimitUse limit={u.limit} /></td><td data-l="Last sign-in">{ago(u.last_login)}</td>
            <td><div class="r nw"><button type="button" class="b" aria-label={'Change ' + u.name} onClick={() => setEdit(u)}>Change</button>{!u.main && (u.passkeys > 0 || u.totp) && <button type="button" class="b" aria-label={'Reset the sign-in of ' + u.name} onClick={() => unlock(u)}>Reset sign-in</button>}{!u.main && <button type="button" class="b d" aria-label={'Remove ' + u.name} onClick={() => remove(u)}>Remove</button>}</div></td></tr>
        ))}</tbody>
      </table></div>
      {edit && <UserForm user={edit === 'new' ? null : edit} close={() => setEdit(null)} saved={reload} />}
      {inviting && <InviteDialog close={() => setInviting(false)} made={invites.reload} />}
    </section>
    <Invites invites={invites.data ?? []} changed={invites.reload} />
    </>
  )
}

function UserForm({ user, close, saved }: { user: User | null; close: () => void; saved: () => void }) {
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [limit, setLimit] = useState(toForm(user?.limit))
  const [role, setRole] = useState<Role>(user?.role ?? 'user')
  const [mb, setMb] = useState(user?.memory_mb == null ? '' : String(user.memory_mb))
  return (
    <Dialog title={user ? 'Change ' + user.name : 'Add a user'} close={close}>
      <Form ok={user ? 'Save' : 'Add user'} busy="Saving" onCancel={close} run={async () => {
        if (user) await put('/users/' + encodeURIComponent(user.name), { ...(password && !user.main && { password }), ...(role !== user.role && { role }), limit: await fromForm(limit), memory_mb: mb === '' ? null : Number(mb) })
        else await post('/users', { name: name.trim(), password, role })
        say(user ? 'Saved' : name.trim() + ' can sign in now')
        saved()
        close()
      }}>
        {!user && <Field label="Name" value={name} set={setName} placeholder="alex" focus />}
        {!user?.main && <Field label={user ? 'New password' : 'Password'} type="password" value={password} set={setPassword} auto="new-password" min={8} required={!user} help={user ? 'Leave it empty to keep the current one.' : 'At least 8 characters. They can change it after they sign in.'} />}
        {user?.main && <p class="mut sm">halos_admin changes its own password itself: under Change your password when signed in, or at the machine’s display.</p>}
        {user && <LimitFields form={limit} set={setLimit} help="For their chats and all their API keys together. Service tokens have limits of their own." />}
        {user && <label class="f">Room for memories, in MB<input class="in" type="number" min={0} max={100000} step={1} value={mb} onInput={(e) => setMb(e.currentTarget.value)} /><span class="mut sm">Leave it empty for the same as everyone.</span></label>}
        {!user?.main && <label class="f">Role<select class="in" value={role} onChange={(e) => setRole(e.currentTarget.value as Role)}><option value="user">User</option><option value="admin">Admin</option></select></label>}
      </Form>
    </Dialog>
  )
}

function Keys({ kind }: { kind: Key['kind'] }) {
  const { data, error, reload } = useGet<Key[]>('/keys')
  const users = useGet<User[]>(kind === 'user' ? '/users' : null)
  const [adding, setAdding] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <section class="pn c">
      <div class="r">
        <p class="mut grow">{kind === 'user' ? 'One key for each app or device. Use counts toward the person who owns the key.' : 'Use one token for a whole LLM proxy, such as LiteLLM, that already manages its own users. halOS counts all its use together.'}</p>
        <button type="button" class="b p" onClick={() => setAdding(true)}>{kind === 'user' ? 'Create an API key' : 'Create a service token'}</button>
      </div>
      <KeyTable keys={data.filter((k) => k.kind === kind)} kind={kind} changed={reload} />
      {adding && <NewKey kind={kind} users={users.data ?? []} close={() => setAdding(false)} made={reload} />}
    </section>
  )
}
