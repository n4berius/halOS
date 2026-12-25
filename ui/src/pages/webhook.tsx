// Alerts to a webhook.
import { useState } from 'preact/hooks'
import { del, post, put, type PhoneKinds, type Webhook } from '../api'
import { ask, refresh, say, useGet } from '../store'
import { Btn, Chip, Field, Form, Wait } from '../ui'
import { ALL, KindBoxes } from './phone'

export function WebhookPanel() {
  const { data, error, reload } = useGet<Webhook>('/webhook', '', 30000)
  const [url, setUrl] = useState('')
  const [open, setOpen] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  const s = data.setup
  const save = async (url: string, kinds: PhoneKinds) => { await put('/webhook', { url, kinds }); reload(); await refresh() }
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>Webhook</h2>{s && !data.error && <Chip kind="ok">On</Chip>}</div>
          <p class="mut sm lead">{s ? <>halOS posts alerts to {s.server}.</> : 'Send alerts to Discord, Slack, your home automation or any address that takes a POST with JSON.'}</p>
        </div>
        {s ? <>
          <button type="button" class="b" onClick={() => ask({ title: 'Turn off the webhook?', text: 'The saved address is deleted.', ok: 'Turn off', danger: true, run: async () => { await del('/webhook'); reload(); await refresh() } })}>Turn off</button>
          <Btn run={async () => { await post('/webhook/test'); say('Test sent to ' + s.server); reload(); await refresh() }}>Send a test</Btn>
          <button type="button" class="b" onClick={() => setOpen(!open)}>Change</button>
        </> : !open && <button type="button" class="b p" onClick={() => setOpen(true)}>Set up</button>}
      </div>
      {data.error && <div class="note er" role="alert"><b>The last alert didn’t go out.</b> {data.error}. halOS tries again.</div>}
      {open && <Form ok="Save" busy="Saving" disabled={!url.trim()} onCancel={() => { setOpen(false); setUrl('') }} run={async () => { await save(url, s?.kinds ?? ALL); setOpen(false); setUrl('') }}>
        <Field label="Webhook address" value={url} set={setUrl} placeholder="https://discord.com/api/webhooks/…" help="It can hold a secret, so halOS doesn’t show it again. Only short headlines are sent." />
      </Form>}
      {s && <KindBoxes kinds={s.kinds} save={(kinds) => save('', kinds)} />}
    </section>
  )
}
