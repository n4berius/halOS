// Invite links: an admin makes one under Users and keys, and whoever opens it makes their own
// account. The code is after the # of the address, so a browser never sends it along with a request.
import { useEffect, useState } from 'preact/hooks'
import { del, post, type Invite, type Plans, type Session } from '../api'
import { date } from '../format'
import { ask, explain, go, setSession, signOut, useGet, useStore } from '../store'
import { Btn, CopyLine, Dialog, Field, Form, Wait } from '../ui'
import { Door } from './gate'

/** An address that only answers in the home network. */
export const homeOnly = (host: string) =>
  !host.includes('.') || /\.(local|lan|home|internal|home\.arpa)$/i.test(host) || /^(10|127|192\.168|172\.(1[6-9]|2\d|3[01])|169\.254)\./.test(host) || /^\[(::1|f[cd]|fe80)/i.test(host)

export function InviteDialog({ close, made }: { close: () => void; made: () => void }) {
  const plans = useGet<{ plans: Plans }>('/limits')
  const [label, setLabel] = useState('')
  const [preset, setPreset] = useState<string | null>(null)
  const [days, setDays] = useState('3')
  const [code, setCode] = useState('')
  if (code) {
    const host = location.hostname
    return (
      <Dialog title="Send this link" close={close}>
        <p>Send it to the person yourself, such as in a message. It works once, for {days === '1' ? '1 day' : days + ' days'}.</p>
        <CopyLine text={location.origin + location.pathname + '#/invite/' + code} />
        <p class={homeOnly(host) ? 'note wa sm' : 'note sm'}>{homeOnly(host)
          ? <>This link only works on your home network, because you opened halOS at <b>{location.host}</b>. For someone elsewhere, open halOS at an address they can reach, then make the link there.</>
          : <>This link works wherever <b>{location.host}</b> leads to this machine. Try it from outside your home if the person is not there.</>}</p>
        <p class="mut sm">halOS doesn’t show this link again. Anyone who has it can use it, so send it only to the person it is for.</p>
        <div class="r end"><button type="button" class="b p" onClick={close}>Done</button></div>
      </Dialog>
    )
  }
  return (
    <Dialog title="Invite someone" close={close}>
      <p class="mut">They choose their own name and password, and can chat, make their own API keys and see their own use.</p>
      <Form ok="Make link" busy="Making" onCancel={close} run={async () => {
        const r = await post<{ code: string }>('/invites', { label: label.trim(), preset, days: Number(days) })
        setCode(r.code)
        made()
      }}>
        <Field label="Who is it for? (only you see this)" value={label} set={setLabel} placeholder="Sam" required={false} focus />
        <label class="f">Limit<select class="in" value={preset ?? ''} onChange={(e) => setPreset(e.currentTarget.value || null)}><option value="">No limit</option>{plans.data?.plans.presets.map((p) => <option key={p.name} value={p.name}>{p.name}</option>)}</select></label>
        <label class="f">The link works for<select class="in" value={days} onChange={(e) => setDays(e.currentTarget.value)}><option value="1">1 day</option><option value="3">3 days</option><option value="7">7 days</option></select></label>
      </Form>
    </Dialog>
  )
}

/** The links that wait for their person. */
export function Invites({ invites, changed }: { invites: Invite[]; changed: () => void }) {
  if (!invites.length) return null
  const cancel = (i: Invite) => ask({ title: 'Cancel this invite link?', text: 'The link stops working.', ok: 'Cancel the link', danger: true, run: async () => { await del('/invites/' + i.id); changed() } })
  return (
    <section class="pn c">
      <h2>Invite links that wait</h2>
      <div class="tw"><table class="t cards">
        <thead><tr><th scope="col">For</th><th scope="col">Limit</th><th scope="col">Made by</th><th scope="col">Works until</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
        <tbody>{invites.map((i) => (
          <tr key={i.id}><th scope="row">{i.label || 'Someone'}</th><td data-l="Limit">{i.preset ?? 'No limit'}</td><td data-l="Made by">{i.by}</td><td data-l="Works until">{date(i.expires)}</td>
            <td><button type="button" class="b d" aria-label={'Cancel the invite for ' + (i.label || 'someone')} onClick={() => cancel(i)}>Cancel</button></td></tr>
        ))}</tbody>
      </table></div>
    </section>
  )
}

/** What the person who got a link sees. */
export function InvitePage({ code }: { code: string }) {
  const { session } = useStore()
  const [state, setState] = useState<'looking' | 'good' | string>('looking')
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const signedIn = session!.state === 'ready'
  useEffect(() => {
    if (signedIn) return
    setState('looking')
    post('/invite', { code }).then(() => setState('good'), (e) => setState(explain(e)))
  }, [code, signedIn])
  if (signedIn) {
    return (
      <Door>
        <h1>You’re signed in</h1>
        <p class="mut">This invite link is for someone who has no account yet. You are signed in as <b>{session!.user?.name}</b>.</p>
        <div class="r"><button type="button" class="b p" onClick={() => go('/')}>Go to halOS</button>{!session!.open && <Btn run={signOut}>Sign out and use the link</Btn>}</div>
      </Door>
    )
  }
  if (state === 'looking') return <Door><Wait error="" retry={() => {}} /></Door>
  if (state !== 'good') {
    return (
      <Door>
        <h1>This link doesn’t work</h1>
        <p role="alert">{state}</p>
        <a class="b" href="#/">Go to the sign-in page</a>
      </Door>
    )
  }
  return (
    <Door>
      <h1>You’re invited</h1>
      <p class="mut">Choose a name and a password for your account on <b>{session!.hostname}</b>.</p>
      <Form ok="Create my account" busy="Creating" run={async () => {
        if (password !== again) throw new Error('The two passwords are not the same.')
        const s = await post<Session>('/invite/accept', { code, name: name.trim(), password })
        location.replace('#/chat')
        setSession(s)
      }}>
        <Field label="Name" value={name} set={setName} auto="username" help="Small letters and digits, such as sam." focus />
        <Field label="Password" type="password" value={password} set={setPassword} auto="new-password" min={8} help="At least 8 characters. A few words in a row work well." />
        <Field label="Password again" type="password" value={again} set={setAgain} auto="new-password" />
      </Form>
    </Door>
  )
}
