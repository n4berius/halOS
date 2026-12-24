// How you sign in: passkeys, and codes from an authenticator app. On the System page and on My access.
import { useState } from 'preact/hooks'
import { post, type Factors, type NewTotp, type Passkey } from '../api'
import { web } from '../format'
import { canUsePasskeys, createPasskey } from '../passkey'
import { isAdmin, say, useGet, useStore } from '../store'
import { Chip, Copy, Dialog, Field, Form, Wait } from '../ui'

const day = (t: number) => new Date(t * 1000).toLocaleDateString([], { day: 'numeric', month: 'short', year: 'numeric' })

export function SignInPanel() {
  const { session } = useStore()
  const { data, error, reload } = useGet<Factors>(session!.open ? null : '/me/factors')
  const [open, setOpen] = useState<'passkey' | 'totp' | 'no-totp' | Passkey | null>(null)
  // Without a password there is nothing to protect yet.
  if (session!.open) return null
  if (!data) return <Wait error={error} retry={reload} />
  const main = session!.user?.name === 'halos_admin'
  const close = () => setOpen(null)
  const works = data.passkeys.some((p) => p.works)
  const here = data.https && canUsePasskeys() && location.origin.startsWith(data.https)
  return (
    <section class="pn c">
      <h2>How you sign in</h2>
      <div class="r">
        <div class="fill">
          <div class="r"><h3>Passkeys</h3>{works && <Chip kind="ok">On</Chip>}</div>
          <p class="mut sm lead">Sign in with your fingerprint, face or PIN, or a security key. {works ? 'This page doesn’t take your password any more.' : 'Once you have one, this page doesn’t take your password any more.'}{main && ' The menu at the machine and SSH still do.'}</p>
          {!data.https && <p class="sm lead">Passkeys need HTTPS. {isAdmin() ? <a href="#/system/network">Set it up under Network first.</a> : 'Ask an admin to set it up.'}</p>}
          {data.https && !here && <p class="sm lead">{canUsePasskeys() || !isSecureContext ? <>To add one, open halOS at <a href={web(data.https)}>{data.https}</a>.</> : 'This browser can’t use passkeys.'}</p>}
        </div>
        {here && <button type="button" class="b" onClick={() => setOpen('passkey')}>Add a passkey</button>}
      </div>
      {data.passkeys.map((p) => (
        <div key={p.id} class="r">
          <div class="fill"><b>{p.name}</b><div class="mut sm">Added {day(p.created)}. {p.last_used ? 'Last used ' + day(p.last_used) + '.' : 'Not used yet.'}{!p.works && ' It was made for ' + p.site + ' and works only there, with HTTPS.'}</div></div>
          <button type="button" class="b d" aria-label={'Remove the passkey ' + p.name} onClick={() => setOpen(p)}>Remove</button>
        </div>
      ))}
      {works && data.passkeys.length === 1 && <p class="note sm">Add a second one on another device, so that a lost phone doesn’t keep you out.</p>}
      <div class="r">
        <div class="fill">
          <div class="r"><h3>Authenticator app</h3>{data.totp && <Chip kind="ok">On</Chip>}</div>
          <p class="mut sm lead">Asks for a code from an app on your phone after the password.{works && ' With a passkey you need no code.'}{data.totp && ` You have ${data.recovery_left} of 8 recovery codes left.`}</p>
        </div>
        {data.totp
          ? <button type="button" class="b" onClick={() => setOpen('no-totp')}>Turn off</button>
          : <button type="button" class="b" onClick={() => setOpen('totp')}>Set up</button>}
      </div>
      {open === 'passkey' && <AddPasskey close={close} done={reload} />}
      {open === 'totp' && <AddTotp close={close} done={reload} />}
      {open === 'no-totp' && <Confirm title="Turn off the authenticator app?" text="The password alone opens your account then." ok="Turn off" path="/me/totp/remove" close={close} done={reload} />}
      {open && typeof open === 'object' && <Confirm title={'Remove ' + open.name + '?'} text={data.passkeys.filter((p) => p.works).length > 1 || !open.works ? 'This passkey stops working.' : 'This is your last passkey that works here. You sign in with your password again.'} ok="Remove" path={`/me/passkeys/${open.id}/remove`} close={close} done={reload} />}
    </section>
  )
}

const Password = (p: { value: string; set: (v: string) => void; focus?: boolean }) => <Field label="Your password" type="password" value={p.value} set={p.set} auto="current-password" focus={p.focus} />

function Confirm(p: { title: string; text: string; ok: string; path: string; close: () => void; done: () => void }) {
  const [password, setPassword] = useState('')
  return (
    <Dialog title={p.title} close={p.close}>
      <p class="mut">{p.text}</p>
      <Form ok={p.ok} danger onCancel={p.close} run={async () => { await post(p.path, { password }); p.done(); p.close() }}>
        <Password value={password} set={setPassword} focus />
      </Form>
    </Dialog>
  )
}

function AddPasskey({ close, done }: { close: () => void; done: () => void }) {
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  return (
    <Dialog title="Add a passkey" close={close}>
      <p class="mut">Your browser asks where to keep it. You are signed out everywhere else.</p>
      <Form ok="Continue" busy="Waiting for the browser" onCancel={close} run={async () => { await createPasskey(name, password); say('Passkey added'); done(); close() }}>
        <Field label="Name for the passkey" value={name} set={setName} placeholder="My phone" focus />
        <Password value={password} set={setPassword} />
      </Form>
    </Dialog>
  )
}

function AddTotp({ close, done }: { close: () => void; done: () => void }) {
  const [password, setPassword] = useState('')
  const [made, setMade] = useState<NewTotp | null>(null)
  const [code, setCode] = useState('')
  const [codes, setCodes] = useState<string[]>([])
  if (codes.length) {
    const all = codes.join('\n')
    return (
      <Dialog title="Save your recovery codes" close={close}>
        <p class="mut">Each one works once in place of a code, if you lose your phone. This is the only time halOS shows them.</p>
        <code class="mono box" style={{ whiteSpace: 'pre' }}>{all}</code>
        <div class="r end"><Copy text={all} /><a class="b" href={'data:text/plain;charset=utf-8,' + encodeURIComponent(all + '\n')} download="halos-recovery-codes.txt">Download</a><button type="button" class="b p" onClick={close}>I saved them</button></div>
      </Dialog>
    )
  }
  if (!made) {
    return (
      <Dialog title="Set up an authenticator app" close={close}>
        <Form ok="Continue" onCancel={close} run={async () => setMade(await post<NewTotp>('/me/totp', { password }))}><Password value={password} set={setPassword} focus /></Form>
      </Dialog>
    )
  }
  return (
    <Dialog title="Set up an authenticator app" close={close}>
      <p class="mut">Scan this with the app, such as Google Authenticator, Aegis or your password manager. Then type the code it shows.</p>
      <img src={'data:image/svg+xml,' + encodeURIComponent(made.picture)} alt="QR code for the authenticator app" width={200} height={200} style={{ alignSelf: 'center', background: '#fff' }} />
      <p class="mut sm">Can’t scan it? Type this key into the app instead:</p>
      <div class="r nw"><code class="mono box fill" style={{ overflowWrap: 'anywhere' }}>{made.secret}</code><Copy text={made.secret} /></div>
      <Form key="code" ok="Turn on" busy="Checking" onCancel={close} run={async () => {
        const r = await post<{ recovery?: string[]; id?: string; time?: number }>('/me/totp/finish', { id: made.id, code })
        if (r.recovery) { setCodes(r.recovery); say('Authenticator app is on'); return done() }
        setMade({ ...made, id: r.id! })
        setCode('')
        const off = Math.abs(r.time! - Date.now() / 1000) > 60
        throw new Error(off ? 'That code isn’t right. The clock of halOS differs from yours: it says ' + new Date(r.time! * 1000).toLocaleString() + '. Codes work only if both are right.' : 'That code isn’t right. Wait for the next one and type that.')
      }}>
        <Field label="Code from the app" value={code} set={setCode} auto="one-time-code" focus />
      </Form>
    </Dialog>
  )
}
