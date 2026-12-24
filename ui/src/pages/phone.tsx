// Alerts on the phone, through the ntfy app.
import { useState } from 'preact/hooks'
import { del, post, put, type Phone, type PhoneKinds } from '../api'
import { ask, refresh, say, useGet } from '../store'
import { Btn, Chip, CopyLine, Dialog, Field, Form, Wait } from '../ui'

const KINDS: [keyof PhoneKinds, string, string][] = [
  ['updates', 'Updates', 'A new version of halOS, an engine or a model'],
  ['drives', 'Drives', 'A drive wears out or runs hot, or the disk is almost full'],
  ['requests', 'Requests', 'Someone asks for more tokens'],
  ['other', 'Everything else', 'An engine stopped, a backup or HTTPS failed, and the like'],
]
const ALL: PhoneKinds = { updates: true, drives: true, requests: true, other: true }
const APPS = [
  ['Android', 'https://play.google.com/store/apps/details?id=io.heckel.ntfy'],
  ['iPhone', 'https://apps.apple.com/app/ntfy/id1625396347'],
  ['F-Droid', 'https://f-droid.org/packages/io.heckel.ntfy/'],
]

export function PhonePanel() {
  const { data, error, reload } = useGet<Phone>('/phone', '', 30000)
  const [own, setOwn] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  const s = data.setup
  const save = async (server: string, kinds: PhoneKinds) => { await put('/phone', { server, kinds }); reload(); await refresh() }
  const via = s?.server || 'ntfy.sh'
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>Alerts on your phone</h2>{s && !data.error && <Chip kind="ok">On</Chip>}</div>
          <p class="mut sm lead">Get a notification when an update is out, a drive has a problem, someone asks for more or something else needs you. It comes through the free ntfy app, without an account.</p>
        </div>
        {s ? <>
          <button type="button" class="b" onClick={() => ask({ title: 'Turn off alerts on the phone?', text: 'Phones stop getting them. If you turn them on again, you add the new topic to the app again.', ok: 'Turn off', danger: true, run: async () => { await del('/phone'); reload(); await refresh() } })}>Turn off</button>
          <Btn run={async () => { await post('/phone/test'); say('Test sent. It should be on your phone in a few seconds.'); reload(); await refresh() }}>Send a test</Btn>
        </> : <Btn kind="p" run={() => save('', ALL)}>Set up</Btn>}
      </div>
      <p class="mut sm">A short headline and this machine’s address pass through {via}, a server on {s?.server ? 'your choice' : 'the internet that isn’t yours'}. No names, keys or chats are sent, and nothing can be approved from the phone.</p>
      {data.error && <div class="note er" role="alert"><b>The last alert didn’t go out.</b> {data.error} halOS tries again.</div>}
      {s && <>
        <h3>Add your phone</h3>
        <ol class="sm">
          <li>Install the ntfy app: {APPS.map(([name, link], i) => <>{i > 0 && ', '}<a href={link} target="_blank" rel="noreferrer">{name}</a></>)}.</li>
          <li>On Android, scan this code with the camera, or <a href={s.link}>open it in ntfy</a> if you read this on the phone. On an iPhone, press + in the app and enter the topic below{s.server && <> and the server {s.server}</>}.</li>
          <li>Press Send a test.</li>
        </ol>
        <img src={'data:image/svg+xml,' + encodeURIComponent(s.picture)} alt="QR code that adds the topic to ntfy on Android" width={200} height={200} style={{ alignSelf: 'center', background: '#fff' }} />
        <CopyLine text={s.topic} />
        <p class="mut sm">Keep the topic to yourself: whoever knows it can read these alerts and send their own. A tap on an alert opens halOS when the phone can reach this machine.</p>
        <h3>What to send</h3>
        {KINDS.map(([id, name, what]) => (
          <label class="radio" key={id}><input type="checkbox" checked={s.kinds[id]} onChange={(e) => { save(s.server, { ...s.kinds, [id]: e.currentTarget.checked }).catch(() => say('That could not be saved.', true)) }} /><span>{name}<span class="mut sm" style={{ display: 'block' }}>{what}</span></span></label>
        ))}
        <div class="r"><button type="button" class="b" onClick={() => setOwn(true)}>{s.server ? 'Change the server' : 'Use your own ntfy server'}</button></div>
        {own && <Server now={s.server} close={() => setOwn(false)} save={(server) => save(server, s.kinds)} />}
      </>}
    </section>
  )
}

function Server({ now, close, save }: { now: string; close: () => void; save: (server: string) => Promise<void> }) {
  const [server, setServer] = useState(now)
  return (
    <Dialog title="Your own ntfy server" close={close}>
      <Form ok="Save" busy="Saving" run={async () => { await save(server); close() }} onCancel={close}>
        <Field label="Server address" required={false} value={server} set={setServer} placeholder="https://ntfy.example.org" help="Leave it empty to use ntfy.sh. Your server must take messages without a sign-in. For iPhones, it also needs upstream-base-url set." />
      </Form>
    </Dialog>
  )
}
