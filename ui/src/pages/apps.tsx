// The halOS apps for computers and phones that are paired with this machine, and the code that pairs
// one. Under Connect an app.
import { useState } from 'preact/hooks'
import { del, post, put, type AppCode, type PairedApp } from '../api'
import { explain, useGet, useStore } from '../store'
import { Copy, Dialog, Form, Toggle, Wait } from '../ui'

const day = (t: number) => new Date(t * 1000).toLocaleDateString([], { day: 'numeric', month: 'short', year: 'numeric' })

export function AppsPanel() {
  const { session } = useStore()
  const { data, error, reload } = useGet<PairedApp[]>(session!.open ? null : '/apps', '', 30000)
  const [adding, setAdding] = useState(false)
  const [failed, setFailed] = useState('')
  const [removing, setRemoving] = useState<PairedApp | null>(null)
  // Without a password nothing can be paired.
  if (session!.open) return null
  if (!data) return <Wait error={error} retry={reload} />
  const me = session!.user?.name
  return (
    <section class="pn c">
      <div class="r"><h2>halOS apps</h2><span class="sp" /><button type="button" class="b" onClick={() => setAdding(true)}>Pair an app</button></div>
      <p class="mut sm">The halOS app for your computer or phone. A paired app is signed in as you until you remove it here. It can chat. It can use the rest of this page only if you let it manage halOS.</p>
      {failed && <p class="err" role="alert">{failed}</p>}
      {data.map((a) => (
        <div key={a.id} class="r">
          <div class="fill"><b>{a.name}</b><div class="mut sm">{a.owner !== me && <>Of {a.owner}. </>}Paired {day(a.created)}. {a.last_used ? 'Last used ' + day(a.last_used) + '.' : 'Not used yet.'}</div></div>
          {(a.owner === me || a.manage) && <span class="r nw sm">Manage halOS<Toggle label={'Let ' + a.name + ' manage halOS'} on={a.manage} set={(manage) => { setFailed(''); put('/apps/' + a.id, { manage }).then(reload, (e) => setFailed(explain(e))) }} /></span>}
          <button type="button" class="b d" aria-label={'Remove the app ' + a.name} onClick={() => setRemoving(a)}>Remove</button>
        </div>
      ))}
      {adding && <Pair close={() => { setAdding(false); reload() }} />}
      {removing && (
        <Dialog title={'Remove ' + removing.name + '?'} close={() => setRemoving(null)}>
          <p class="mut">It is signed out at once. Pair it again to use it.</p>
          <Form ok="Remove" danger onCancel={() => setRemoving(null)} run={async () => { await del('/apps/' + removing.id); reload(); setRemoving(null) }} />
        </Dialog>
      )}
    </section>
  )
}

function Pair({ close }: { close: () => void }) {
  const [made, setMade] = useState<AppCode | null>(null)
  const [manage, setManage] = useState(false)
  // The address this page was opened at reaches this machine. The machine itself is the exception.
  const here = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname) ? null : location.hostname
  if (!made) {
    return (
      <Dialog title="Pair an app" close={close}>
        <p class="mut">Open the halOS app on your computer or phone, then get a code to type into it.</p>
        <Form ok="Get a code" onCancel={close} run={async () => setMade(await post<AppCode>('/apps/code', { host: here, manage }))}>
          <div class="r nw"><div class="fill"><b>Let this app manage halOS</b><div class="mut sm">Use this page from the app, with your rights. Whoever has the unlocked phone or computer can too. Passwords, people, keys and backups still need a browser.</div></div><Toggle label="Let this app manage halOS" on={manage} set={setManage} /></div>
        </Form>
      </Dialog>
    )
  }
  const code = made.code.slice(0, 4) + ' ' + made.code.slice(4)
  return (
    <Dialog title="Type this into the app" close={close}>
      <div class="r nw"><code class="mono box fill big">{made.host}</code><Copy text={made.host} /></div>
      <div class="r nw"><code class="mono box fill big">{code}</code><Copy text={made.code} /></div>
      <p class="mut sm">The code works once, for {Math.round(made.seconds / 60)} minutes. The app’s device must be on a network that reaches this machine on port {made.port}.</p>
      <p class="mut sm">On a phone you can scan this instead:</p>
      <img src={'data:image/svg+xml,' + encodeURIComponent(made.picture)} alt="QR code that pairs the app" width={200} height={200} style={{ alignSelf: 'center', background: '#fff' }} />
      <div class="r end"><button type="button" class="b p" onClick={close}>Done</button></div>
    </Dialog>
  )
}
