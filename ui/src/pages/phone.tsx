// Alerts on the phone, through the ntfy app.
import { useState } from 'preact/hooks'
import { del, post, put, type Phone, type PhoneKinds } from '../api'
import { ask, refresh, say, useGet } from '../store'
import { Btn, Chip, CopyLine, Field, Form, Wait } from '../ui'

const KINDS: [keyof PhoneKinds, string, string][] = [
  ['updates', 'Updates', 'A new version of halOS, an engine or a model'],
  ['drives', 'Drives', 'A drive wears out or runs hot, or the disk is almost full'],
  ['requests', 'Requests', 'Someone asks for more tokens'],
  ['other', 'Everything else', 'An engine stopped, a backup or HTTPS failed, and the like'],
]
export const ALL: PhoneKinds = { updates: true, drives: true, requests: true, other: true }
const APPS = [
  ['Android', 'https://play.google.com/store/apps/details?id=io.heckel.ntfy'],
  ['iPhone', 'https://apps.apple.com/app/ntfy/id1625396347'],
  ['F-Droid', 'https://f-droid.org/packages/io.heckel.ntfy/'],
]

export function PhonePanel() {
  const { data, error, reload } = useGet<Phone>('/phone', '', 30000)
  // What is chosen but not saved yet.
  const [picked, setPicked] = useState<boolean | null>(null)
  const [typed, setTyped] = useState<string | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  const s = data.setup
  const save = async (server: string, kinds: PhoneKinds) => { await put('/phone', { server, kinds }); reload(); await refresh() }
  const local = picked ?? !!s?.server
  const address = typed ?? s?.server ?? ''
  const unsaved = local && (!s?.server || address !== s.server)
  const saveLocal = async () => { await save(address, s?.kinds ?? ALL); setPicked(null); setTyped(null) }
  const official = () => {
    setTyped(null)
    if (!s?.server) return setPicked(null)
    save('', s.kinds).then(() => setPicked(null), () => say('That could not be saved.', true))
  }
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
        </> : !local && <Btn kind="p" run={() => save('', ALL)}>Set up</Btn>}
      </div>
      <fieldset class="c" style={{ border: 0, padding: 0, margin: 0 }}>
        <legend>Which ntfy server</legend>
        <label class="radio"><input type="radio" name="ntfy" checked={!local} onChange={official} /><span>Official<span class="mut sm" style={{ display: 'block' }}>ntfy.sh, on the internet. Nothing to install on your network.</span></span></label>
        <label class="radio"><input type="radio" name="ntfy" checked={local} onChange={() => setPicked(true)} /><span>Local only<span class="mut sm" style={{ display: 'block' }}>Your own ntfy server. Alerts don’t go to the official one.</span></span></label>
      </fieldset>
      {local && <Form ok={s ? 'Save address' : 'Set up'} busy="Saving" disabled={!unsaved || !address.trim()} run={saveLocal}>
        <Field label="Address of your ntfy server" value={address} set={setTyped} placeholder="http://192.168.1.10" help="It must take messages without a sign-in. An iPhone only gets them at once if the server has upstream-base-url set, which tells ntfy.sh that there is a message, not what it says." />
      </Form>}
      <p class="mut sm">Only a short headline and this machine’s address are sent. No names, keys or chats, and nothing can be approved from the phone.</p>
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
        <KindBoxes kinds={s.kinds} save={(kinds) => save(s.server, kinds)} />
      </>}
    </section>
  )
}

export function KindBoxes({ kinds, save }: { kinds: PhoneKinds; save: (kinds: PhoneKinds) => Promise<void> }) {
  return (
    <>
      <h3>What to send</h3>
      {KINDS.map(([id, name, what]) => (
        <label class="radio" key={id}><input type="checkbox" checked={kinds[id]} onChange={(e) => { save({ ...kinds, [id]: e.currentTarget.checked }).catch(() => say('That could not be saved.', true)) }} /><span>{name}<span class="mut sm" style={{ display: 'block' }}>{what}</span></span></label>
      ))}
    </>
  )
}
