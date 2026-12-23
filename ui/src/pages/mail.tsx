// Alerts by email.
import { useState } from 'preact/hooks'
import { del, post, put, type Mail, type MailAccount } from '../api'
import { ask, refresh, say, useGet } from '../store'
import { Btn, Chip, Dialog, Field, Form, Wait } from '../ui'

type Server = Pick<MailAccount, 'host' | 'port' | 'security'>
const SERVICES: (Server & { id: string; name: string; help: string; link: string })[] = [
  { id: 'gmail', name: 'Gmail', host: 'smtp.gmail.com', port: 465, security: 'tls', help: 'Gmail needs an app password, not your normal one. 2-Step Verification must be on.', link: 'https://myaccount.google.com/apppasswords' },
  { id: 'icloud', name: 'iCloud Mail', host: 'smtp.mail.me.com', port: 587, security: 'starttls', help: 'iCloud needs an app-specific password, not your normal one.', link: 'https://account.apple.com' },
  { id: 'fastmail', name: 'Fastmail', host: 'smtp.fastmail.com', port: 465, security: 'tls', help: 'Fastmail needs an app password, not your normal one.', link: 'https://app.fastmail.com/settings/security' },
]

export function MailPanel() {
  const { data, error, reload } = useGet<Mail>('/mail', '', 30000)
  const [open, setOpen] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  const a = data.account
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>Alerts by email</h2>{a && !data.error && <Chip kind="ok">On</Chip>}</div>
          <p class="mut sm lead">{a ? <>halOS writes to {a.to} when an engine stops, the disk fills up, an update is out or something else needs you.</> : 'Get an email when an engine stops, the disk fills up, an update is out or something else needs you. halOS sends it through your own mail account.'}</p>
        </div>
        {a && <>
          <button type="button" class="b" onClick={() => ask({ title: 'Turn off alerts by email?', text: 'The saved mail account is deleted. Alerts still show on this page.', ok: 'Turn off', danger: true, run: async () => { await del('/mail'); reload(); await refresh() } })}>Turn off</button>
          <Btn run={async () => { await post('/mail/test'); say('Test email sent to ' + a.to); reload(); await refresh() }}>Send a test</Btn>
        </>}
        <button type="button" class={'b' + (a ? '' : ' p')} onClick={() => setOpen(true)}>{a ? 'Change' : 'Set up'}</button>
      </div>
      {data.error && <div class="note er" role="alert"><b>The last email didn’t go out.</b> {data.error} halOS tries again.</div>}
      {open && <Setup now={a} close={() => setOpen(false)} done={(to) => { setOpen(false); reload(); refresh(); say('Test email sent to ' + to) }} />}
    </section>
  )
}

function Setup({ now, close, done }: { now: MailAccount | null; close: () => void; done: (to: string) => void }) {
  const [by, setBy] = useState(now ? SERVICES.find((s) => s.host === now.host)?.id ?? 'other' : '')
  const [server, setServer] = useState<Server>(now ?? { host: '', port: 465, security: 'tls' })
  const [user, setUser] = useState(now?.user ?? '')
  const [password, setPassword] = useState('')
  const [from, setFrom] = useState(now?.from ?? '')
  const [to, setTo] = useState(now?.to ?? '')
  const s = SERVICES.find((x) => x.id === by)
  const kept = !!now?.password_set && now.host === server.host && now.user === user
  const pick = (id: string) => {
    setBy(id)
    const x = SERVICES.find((y) => y.id === id)
    setServer(x ? { host: x.host, port: x.port, security: x.security } : { host: '', port: 465, security: 'tls' })
  }
  const run = async () => {
    // With these services, the user name is the address.
    const sender = s ? user : from
    await put('/mail', { ...server, user, password, from: sender, to: to || sender })
    done(to || sender)
  }
  return (
    <Dialog title="Alerts by email" close={close}>
      <Form ok="Save and send a test" busy="Sending a test" disabled={!by} run={run} onCancel={close}>
        <label class="f">Your mail service<select class="in" required value={by} onChange={(e) => pick(e.currentTarget.value)}>
          <option value="" disabled>Choose</option>
          {SERVICES.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
          <option value="other">Another mail server</option>
        </select></label>
        {by === 'other' && <>
          <Field label="Mail server (SMTP)" value={server.host} set={(host) => setServer({ ...server, host })} placeholder="smtp.example.org" />
          <label class="f">Encryption<select class="in" value={server.security} onChange={(e) => {
            const security = e.currentTarget.value as Server['security']
            setServer({ ...server, security, port: { tls: 465, starttls: 587, none: 25 }[security] })
          }}>
            <option value="tls">TLS (mostly port 465)</option>
            <option value="starttls">STARTTLS (mostly port 587)</option>
            <option value="none">None, for a server on your own network</option>
          </select></label>
          <Field label="Port" value={String(server.port)} set={(p) => setServer({ ...server, port: Number(p.replace(/\D/g, '').slice(0, 5)) })} />
        </>}
        {s && <p class="mut sm">{s.help} <a href={s.link} target="_blank" rel="noreferrer">Create one</a></p>}
        {by && <>
          <Field label={s ? 'Your address there' : 'User name'} type={s ? 'email' : 'text'} required={!!s} value={user} set={setUser} help={s ? undefined : 'Leave it empty if the server needs none.'} />
          {(s || user) && <Field label={s ? 'App password' : 'Password'} type="password" required={!kept} value={password} set={setPassword} help={kept ? 'Leave it empty to keep the saved one.' : undefined} />}
          {!s && <Field label="Send from" type="email" value={from} set={setFrom} placeholder="halos@example.org" />}
          <Field label="Send alerts to" type="email" required={false} value={to} set={setTo} help="Leave it empty to send them to the same address." />
        </>}
      </Form>
    </Dialog>
  )
}
