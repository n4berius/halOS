// The Hugging Face access token: under Users and keys, and what points there from the models.
import { useState } from 'preact/hooks'
import { put, type Settings } from '../api'
import { ask, isAdmin, say, useGet } from '../store'
import { Chip, Field, Form, Wait } from '../ui'

const TOKENS = 'https://huggingface.co/settings/tokens'

export function HuggingFace() {
  const { data, error, reload } = useGet<Settings>('/settings')
  const [token, setToken] = useState('')
  const [edit, setEdit] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  const who = data.hf_account
  const remove = () => ask({ title: 'Remove the token?', text: 'Models that need access can no longer be downloaded. Models already here stay. The token itself keeps working until you delete it on Hugging Face.', ok: 'Remove', danger: true, run: async () => { await put('/settings', { hf_token: '' }); say('Token removed'); reload() } })
  return (
    <section class="pn c">
      <h2>Hugging Face token</h2>
      <p class="mut lead">Most models come from Hugging Face. They download without a token, but with one Hugging Face lets you download more before it asks you to slow down. You also need one for models whose maker asks you to accept terms first.</p>
      {data.hf_token_set && !edit ? <>
        <div class="r"><Chip kind="ok">Token saved</Chip>{who?.name && <span>Account <b>{who.name}</b></span>}<span class="sp" />
          <button type="button" class="b" onClick={() => setEdit(true)}>Replace</button>
          <button type="button" class="b d" onClick={remove}>Remove</button></div>
        {who?.role === 'write' && <p class="note wa">This token can also change what is in your Hugging Face account. halOS only needs one of the type Read.</p>}
        {who?.role === 'fineGrained' && <p class="mut sm">This is a fine-grained token. For models with terms, it needs the permission to read public gated repositories.</p>}
        <p class="mut sm">For a model with terms, open its page on Hugging Face with this account and accept them there. Then download it here.</p>
      </> : <Form ok="Check and save" busy="Checking" onCancel={edit ? () => { setToken(''); setEdit(false) } : undefined} run={async () => { await put('/settings', { hf_token: token.trim() }); setToken(''); setEdit(false); say('Token saved'); reload() }}>
        <p><a href={TOKENS} target="_blank" rel="noreferrer">Create a token on Hugging Face</a> with the type <b>Read</b>, then paste it here.</p>
        <Field label="Token" type="password" value={token} set={setToken} placeholder="hf_..." auto="off" help="It is kept with halOS’s other secrets and is never shown again." />
      </Form>}
    </section>
  )
}

/** Says that a token helps, as long as there is none. */
export function WantToken() {
  const { data } = useGet<Settings>(isAdmin() ? '/settings' : null)
  if (!data || data.hf_token_set) return null
  return <p class="mut sm">Do you have a Hugging Face account? <a href="#/credentials/huggingface">Add your token</a> for higher download limits and for models that ask you to accept terms.</p>
}

/** A message with the model's page and the place for the token to click on. */
export function Links({ text }: { text: string }) {
  return <>{text.split(/(huggingface\.co\/[\w.-]+\/[\w.-]*\w|under Users and keys)/).map((t) =>
    t.startsWith('huggingface.co/') ? <a href={'https://' + t} target="_blank" rel="noreferrer">{t}</a>
      : t === 'under Users and keys' ? <a href="#/credentials/huggingface">{t}</a> : t)}</>
}
