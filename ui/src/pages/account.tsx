// Change your own password. Used in Settings, on My access and in the menu at the foot of the sidebar.
import { useState } from 'preact/hooks'
import { post, type Session } from '../api'
import { say, setSession, useStore } from '../store'
import { Field, Form } from '../ui'

export function Account({ cancel }: { cancel?: () => void }) {
  const first = !!useStore().session?.open
  const [current, setCurrent] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  return (
    <Form ok={first ? 'Save password' : 'Change password'} busy="Saving" onCancel={cancel} run={async () => {
      if (password !== again) throw new Error('The two new passwords are not the same.')
      if (first) setSession(await post<Session>('/setup', { password }))
      else await post('/me/password', { current, password })
      setCurrent(''); setPassword(''); setAgain('')
      say(first ? 'Password saved' : 'Password changed')
      cancel?.()
    }}>
      {first
        ? <p class="mut">For the main admin, <b>halos_admin</b>. Everybody has to sign in from then on.</p>
        : <Field label="Current password" type="password" value={current} set={setCurrent} auto="current-password" />}
      <Field label="New password" type="password" value={password} set={setPassword} auto="new-password" min={8} help="At least 8 characters." />
      <Field label="New password again" type="password" value={again} set={setAgain} auto="new-password" />
    </Form>
  )
}
