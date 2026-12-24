// The machine's address on the network.
import { useEffect, useState } from 'preact/hooks'
import { ApiError, post, put, type Network, type Port } from '../api'
import { isKeepCode } from '../path'
import { say, useGet } from '../store'
import { Bar, Chip, Dialog, Field, Form, Wait } from '../ui'

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

export function NetworkPanel() {
  const { data, error, reload } = useGet<Network>('/network', '', 10000)
  const [open, setOpen] = useState<Port | null>(null)
  const [moving, setMoving] = useState<{ url: string; code: string } | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <section class="pn c">
      <h2>Network</h2>
      {data.error && <div class="note er" role="alert"><b>The old address is back.</b> {data.error}</div>}
      {!data.ports.length && <p class="mut">No wired network port was found.</p>}
      <div class="rows">{data.ports.map((p) => (
        <div key={p.name} class="r">
          <div class="grow">
            <b>{p.name}</b> {p.connected ? <Chip kind="ok">Connected</Chip> : <Chip>No connection</Chip>}
            {p.connected && <p class="mut sm">{p.address || 'No address'}, {p.automatic ? 'given by your router' : 'fixed'}{p.gateway && `. Router ${p.gateway}`}{p.dns && `. DNS server ${p.dns}`}</p>}
          </div>
          <button type="button" class="b" disabled={data.changing} aria-label={'Change ' + p.name} onClick={() => setOpen(p)}>Change</button>
        </div>
      ))}</div>
      {open && <Change port={open} close={() => setOpen(null)} begun={(address, code) => {
        setOpen(null)
        if (address) setMoving({ url: at(address), code })
        else { say('Asking your router for an address'); setTimeout(reload, 5000) }
      }} />}
      {moving && <Moving {...moving} close={() => { setMoving(null); reload() }} />}
    </section>
  )
}

function at(address: string) {
  const port = location.protocol === 'http:' && location.port ? ':' + location.port : ''
  return `http://${address.split('/')[0].trim()}${port}`
}

function Change({ port, close, begun }: { port: Port; close: () => void; begun: (address: string, code: string) => void }) {
  const [automatic, setAutomatic] = useState(port.automatic)
  const [address, setAddress] = useState(port.address)
  const [gateway, setGateway] = useState(port.gateway)
  const [dns, setDns] = useState(port.dns === port.gateway ? '' : port.dns)
  const run = async () => {
    const r = await put<{ code: string }>('/network', { port: port.name, automatic, address, gateway, dns })
    begun(automatic ? '' : address, r.code)
  }
  return (
    <Dialog title={'Address of ' + port.name} close={close}>
      <Form ok="Change" busy="Changing" run={run} onCancel={close}>
        <label class="f">How this machine gets its address<select class="in" value={automatic ? 'auto' : 'fixed'} onChange={(e) => setAutomatic(e.currentTarget.value === 'auto')}>
          <option value="auto">Automatic, from your router</option>
          <option value="fixed">A fixed address</option>
        </select></label>
        {automatic
          ? <p class="mut sm">The address can change. If this page stops answering, the new one is on the machine’s own display and in your router’s list of devices.</p>
          : <>
            <Field label="Address" value={address} set={setAddress} placeholder="192.168.1.20/24" help="With its size at the end, mostly /24. Pick one that your router doesn’t give to other devices." />
            <Field label="Router" value={gateway} set={setGateway} placeholder="192.168.1.1" />
            <Field label="DNS server" required={false} value={dns} set={setDns} help="Leave it empty to use the router." />
            <p class="mut sm">If this page can’t reach halOS at the new address within two minutes, the old one comes back by itself.</p>
          </>}
      </Form>
    </Dialog>
  )
}

/** Waits for halOS at the new address, then goes there. */
function Moving({ url, code, close }: { url: string; code: string; close: () => void }) {
  const there = `${url}/#/keep/${code}`
  // A page opened with HTTPS may not ask an http address.
  const secure = location.protocol === 'https:'
  const [late, setLate] = useState(false)
  useEffect(() => {
    let live = true
    const from = Date.now()
    const look = async () => {
      await sleep(2500)
      while (live && Date.now() - from < 160000) {
        if (!secure) {
          try {
            await fetch(url + '/api/session', { mode: 'no-cors', cache: 'no-store', signal: AbortSignal.timeout(3000) })
            if (!live) return
            if (url === location.origin) { if (await keep(code)) { say('The new address works'); close() } else setLate(true) }
            else location.href = there
            return
          } catch { /* not yet */ }
        }
        await sleep(2000)
      }
      if (live) setLate(true)
    }
    look()
    return () => { live = false }
  }, [])
  return (
    <Dialog title="Moving to the new address" close={close}>
      {late
        ? <p role="alert">halOS wasn’t reached at {url}. The old address is back.</p>
        : <>
          <Bar part={null} label="Moving to the new address" />
          <p role="status">{secure ? <>Open <a href={there}>{url}</a> now to keep the new address. </> : <>This page goes to <a href={there}>{url}</a> by itself. You sign in again there. </>}If that doesn’t work within two minutes, the old address comes back.</p>
        </>}
    </Dialog>
  )
}

/** Tells halOS that its new address works. Needs no sign-in: the code is enough. */
export async function keep(code: string): Promise<boolean> {
  if (!isKeepCode(code)) return false
  for (let i = 0; i < 40; i++) {
    try { await post('/network/keep/' + code); return true } catch (e) {
      if (e instanceof ApiError && e.status === 404) return false // the old address is back
    }
    await sleep(1000)
  }
  return false
}
