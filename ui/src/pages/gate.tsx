// First run (choose the halos_admin password) and sign in.
import type { ComponentChildren } from 'preact'
import { useEffect, useState } from 'preact/hooks'
import { canUsePasskeys, signInWithPasskey } from '../passkey'
import { get, post, type Session } from '../api'
import { Brand } from '../app'
import { web } from '../format'
import { go, setSession, useStore } from '../store'
import { Btn, Field, Form } from '../ui'
import { Falling, season } from '../seasonal'
import { Core, useGlance } from './core'
import { NexusNote } from './machines'

function Unlock() {
  const [key, setKey] = useState('')
  return (
    <Door>
      <h1>Unlock halOS</h1>
      <p class="mut">The settings on this machine are encrypted and didn’t open by themselves. This happens when the drive moves to another machine or its security chip was reset. Your models are safe.</p>
      <Form ok="Unlock" busy="Unlocking" run={async () => setSession(await post<Session>('/unlock', { key }))}>
        <Field label="Recovery key" value={key} set={setKey} help="The 64 letters you saved when you set up halOS. Capitals, spaces and dashes don’t matter." focus />
      </Form>
    </Door>
  )
}

/** The form at one side, the machine at the other. On a phone the machine comes first. */
export function Door({ children }: { children: ComponentChildren }) {
  const { session } = useStore()
  const today = season()
  const glance = useGlance(session!.state !== 'locked')
  return (
    <div class="door">
      <main class="door-form">
        {today && <div class="door-fall" aria-hidden="true"><Falling today={today} /></div>}
        <section class="c"><Brand today={today} greet /><NexusNote />{children}</section>
      </main>
      <Core host={session!.hostname} glance={glance} />
    </div>
  )
}

export function Gate() {
  const { session } = useStore()
  return session!.state === 'locked' ? <Unlock /> : <SignIn />
}

function SignIn() {
  const wide = matchMedia('(min-width: 761px)').matches
  const { session } = useStore()
  const setup = session!.state === 'setup'
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const [code, setCode] = useState<string | null>(null)
  const [at, setAt] = useState(session!.passkey_at)
  // After signing out the page still has the answer from before, and a passkey may have come since.
  useEffect(() => { get<Session>('/session').then((s) => { setAt(s.passkey_at); if (s.state === 'signed_out') setSession(s) }, () => {}) }, [])
  const run = async () => {
    if (setup && password !== again) throw new Error('The two passwords are not the same.')
    const s = await post<Session & { code_needed?: boolean }>(setup ? '/setup' : '/login', setup ? { password } : { name: name.trim(), password, code })
    if (s.code_needed) return setCode('')
    if (setup) go('/dashboard')
    setSession(s)
  }
  return (
    <Door>
      <h1>{setup ? 'Welcome to halOS' : 'Sign in'}</h1>
      {setup && <p class="mut">Choose a password for the main admin, <b>halos_admin</b>. You sign in with it here, and it is also the password at the machine itself.</p>}
      {!setup && at && (location.origin.startsWith(at)
        ? canUsePasskeys() && <Btn kind="p" busy="Waiting for the browser" run={async () => setSession(await signInWithPasskey())}>Sign in with a passkey</Btn>
        : <p class="note sm">To sign in with a passkey, open halOS at <a href={web(at)}>{at}</a>.</p>)}
      <Form key={session!.state} ok={setup ? 'Save and continue' : 'Sign in'} busy={setup ? 'Saving' : 'Signing in'} run={run}>
        {setup
          ? <input type="text" name="username" autocomplete="username" value="halos_admin" readOnly hidden />
          : <Field label="Name" value={name} set={setName} auto="username" focus={wide} />}
        <Field label="Password" type="password" value={password} set={setPassword} auto={setup ? 'new-password' : 'current-password'} min={setup ? 8 : undefined} help={setup ? 'At least 8 characters. A few words in a row work well.' : undefined} focus={setup && wide} />
        {code !== null && <Field label="Code" value={code} set={setCode} auto="one-time-code" help="From your authenticator app, or one of your recovery codes." focus />}
        {setup && <Field label="Password again" type="password" value={again} set={setAgain} auto="new-password" />}
      </Form>
      {!setup && <p class="mut sm">Forgot your name or password, or lost your passkey or phone? Another admin can help under Users and keys. For the main admin, plug a screen and keyboard into the machine: its menu shows the name, sets a new password and removes passkeys.</p>}
    </Door>
  )
}
