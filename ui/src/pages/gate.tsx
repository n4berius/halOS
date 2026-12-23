// First run (choose the halos_admin password) and sign in.
import { useState } from 'preact/hooks'
import { post, type Session } from '../api'
import { Brand } from '../app'
import { go, setSession, useStore } from '../store'
import { Field, Form } from '../ui'

function Unlock() {
  const [key, setKey] = useState('')
  return (
    <main class="gate"><section class="pn c">
      <Brand />
      <h1>Unlock halOS</h1>
      <p class="mut">The settings on this machine are encrypted and didn’t open by themselves. This happens when the drive moves to another machine or its security chip was reset. Your models are safe.</p>
      <Form ok="Unlock" busy="Unlocking" run={async () => setSession(await post<Session>('/unlock', { key }))}>
        <Field label="Recovery key" value={key} set={setKey} help="The 64 letters you saved when you set up halOS. Capitals, spaces and dashes don’t matter." focus />
      </Form>
    </section></main>
  )
}

export function Gate() {
  const { session } = useStore()
  return session!.state === 'locked' ? <Unlock /> : <SignIn />
}

function SignIn() {
  const { session } = useStore()
  const setup = session!.state === 'setup'
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const run = async () => {
    if (setup && password !== again) throw new Error('The two passwords are not the same.')
    const s = await post<Session>(setup ? '/setup' : '/login', setup ? { password } : { name: name.trim(), password })
    if (setup) go('/dashboard')
    setSession(s)
  }
  return (
    <main class="gate"><section class="pn c">
      <Brand />
      <h1>{setup ? 'Welcome to halOS' : 'Sign in'}</h1>
      {setup && <p class="mut">Choose a password for the main admin, <b>halos_admin</b>. You sign in with it here, and it is also the password at the machine itself.</p>}
      <Form key={session!.state} ok={setup ? 'Save and continue' : 'Sign in'} busy={setup ? 'Saving' : 'Signing in'} run={run}>
        {setup
          ? <input type="text" name="username" autocomplete="username" value="halos_admin" readOnly hidden />
          : <Field label="Name" value={name} set={setName} auto="username" focus />}
        <Field label="Password" type="password" value={password} set={setPassword} auto={setup ? 'new-password' : 'current-password'} min={setup ? 8 : undefined} help={setup ? 'At least 8 characters. A few words in a row work well.' : undefined} focus={setup} />
        {setup && <Field label="Password again" type="password" value={again} set={setAgain} auto="new-password" />}
      </Form>
      {!setup && <p class="mut sm">Forgot your name or password? Another admin can look under Credentials. For the main admin, plug a screen and keyboard into the machine: its menu shows the name and sets a new password.</p>}
    </section></main>
  )
}
