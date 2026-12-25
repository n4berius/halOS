// HTTPS with a certificate from Let's Encrypt.
import { useState } from 'preact/hooks'
import { del, put, type Https } from '../api'
import { web } from '../format'
import { ask, say, useGet } from '../store'
import { Bar, Chip, Dialog, Field, Form, Wait } from '../ui'

export function HttpsPanel() {
  const [soon, setSoon] = useState(false)
  const { data, error, reload } = useGet<Https>('/https', '', soon ? 1500 : 30000)
  const [open, setOpen] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  // Passkeys belong to the name. Without it the password counts again.
  const back = data.passkeys ? ` ${data.passkeys === 1 ? 'One account signs in with a passkey. It goes' : data.passkeys + ' accounts sign in with a passkey. They go'} back to the password until HTTPS is on again for ${new URL(data.url!).host}.` : ''
  if (data.busy !== soon) setSoon(data.busy)
  const day = data.expires && new Date(data.expires * 1000).toLocaleDateString([], { day: 'numeric', month: 'long', year: 'numeric' })
  return (
    <section class="pn c" data-tour="https">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>HTTPS</h2>{data.url && <Chip kind="ok">On</Chip>}</div>
          {data.url
            ? <p class="mut sm lead">Encrypts what you type and read, at <a href={web(data.url)}>{data.url}</a>. The certificate is good until {day} and renews by itself.</p>
            : <p class="mut sm lead">Encrypts what you type and read on your network, with a free certificate from Let’s Encrypt. You need a name from a domain you own, or a free one from DuckDNS.</p>}
        </div>
        {data.name && <button type="button" class="b" disabled={data.busy} onClick={() => ask({ title: 'Turn off HTTPS?', text: 'The page stays open at the http address. The certificate and the saved key of your DNS provider are deleted.' + back, ok: 'Turn off', danger: true, run: async () => { await del('/https'); reload() } })}>Turn off</button>}
        <button type="button" class={'b' + (data.name ? '' : ' p')} disabled={data.busy} onClick={() => setOpen(true)}>{data.name ? 'Change' : 'Set up'}</button>
      </div>
      {data.busy && <div role="status" class="c tight"><Bar part={null} label="Getting the certificate" /><span class="mut sm">{data.step}. This can take a few minutes, and you can leave this page.</span></div>}
      {!data.busy && data.error && <div class="note er" role="alert"><b>No certificate for {data.name}.</b> {data.error} {data.url ? 'The one you have still works.' : ''}</div>}
      {open && <Setup now={data} close={() => setOpen(false)} begun={() => { setOpen(false); setSoon(true); reload(); say('Getting the certificate') }} />}
    </section>
  )
}

function Setup({ now, close, begun }: { now: Https; close: () => void; begun: () => void }) {
  const [name, setName] = useState(now.name)
  const [by, setBy] = useState(now.name && !now.provider ? 'http' : now.provider ?? '')
  const [keys, setKeys] = useState<Record<string, string>>({})
  const p = now.providers.find((x) => x.id === by)
  const kept = !!p && now.provider === p.id
  const run = async () => {
    await put('/https', { name, provider: p?.id ?? null, credentials: keys })
    begun()
  }
  return (
    <Dialog title="Set up HTTPS" close={close}>
      <Form ok="Get certificate" busy="Starting" disabled={!by} run={run} onCancel={close}>
        <Field label="Name of this machine" value={name} set={setName} placeholder="halos.example.org" help="At your DNS provider, point this name to this machine’s address on your network." focus />
        {now.passkeys > 0 && name.trim().toLowerCase() !== now.name && <p class="note wa sm">Passkeys work only for the name they were made for. With a new name, {now.passkeys === 1 ? 'the account that has one goes' : `the ${now.passkeys} accounts that have one go`} back to the password and can add a new passkey.</p>}
        <label class="f">Who manages the domain’s DNS<select class="in" required value={by} onChange={(e) => { setBy(e.currentTarget.value); setKeys({}) }}>
          <option value="" disabled>Choose</option>
          {now.providers.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
          <option value="http">Another provider (port 80 must be open)</option>
        </select></label>
        {p && <>
          <p class="mut sm">{p.help} <a href={web(p.link)} target="_blank" rel="noreferrer">Open {p.name}</a></p>
          {p.fields.map((f) => <Field key={p.id + f.id} label={f.label} type={f.secret ? 'password' : 'text'} required={!kept} value={keys[f.id] ?? ''} set={(v) => setKeys((k) => ({ ...k, [f.id]: v }))} help={kept ? 'Leave it empty to keep the saved one.' : undefined} />)}
        </>}
        {by === 'http' && <p class="note wa sm">This way only works if the internet can reach this machine: the name must point to your public address, and your router must pass port 80 on to this machine. With one of the providers above, nothing has to be open.</p>}
        <p class="mut sm">By going on you accept the <a href="https://letsencrypt.org/repository/" target="_blank" rel="noreferrer">terms of Let’s Encrypt</a>. The name becomes public in its list of certificates.</p>
      </Form>
    </Dialog>
  )
}
