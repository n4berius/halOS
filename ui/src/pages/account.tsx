// Change your own password. Used on the System page, on My access and in the account menu.
import { useState } from 'preact/hooks'
import { post } from '../api'
import { say } from '../store'
import { Field, Form } from '../ui'

export function Account({ cancel }: { cancel?: () => void }) {
  const [current, setCurrent] = useState('')
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  return (
    <Form ok="Change password" busy="Saving" onCancel={cancel} run={async () => {
      if (password !== again) throw new Error('The two new passwords are not the same.')
      await post('/me/password', { current, password })
      setCurrent(''); setPassword(''); setAgain('')
      say('Password changed')
      cancel?.()
    }}>
      <Field label="Current password" type="password" value={current} set={setCurrent} auto="current-password" />
      <Field label="New password" type="password" value={password} set={setPassword} auto="new-password" min={8} help="At least 8 characters." />
      <Field label="New password again" type="password" value={again} set={setAgain} auto="new-password" />
    </Form>
  )
}
