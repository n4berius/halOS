// The machine's ports and their addresses.
import { useEffect, useState } from 'preact/hooks'
import { ApiError, post, put, type Address, type Bond, type BondMode, type Network, type Port } from '../api'
import { isKeepCode } from '../path'
import { say, useGet } from '../store'
import { Bar, Btn, Chip, Dialog, Field, Form, Wait } from '../ui'

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

export function NetworkPanel() {
  const [waiting, setWaiting] = useState(false)
  const { data, error, reload } = useGet<Network>('/network', '', waiting ? 2000 : 10000)
  const [open, setOpen] = useState<Port | Bond | null>(null)
  const [combining, setCombining] = useState(false)
  const [apart, setApart] = useState<Bond | null>(null)
  const [moving, setMoving] = useState<{ url: string; code: string } | null>(null)
  useEffect(() => { if (data) setWaiting(data.changing) }, [data])
  if (!data) return <Wait error={error} retry={reload} />

  // `address` is what the page's own port moves to. Anywhere else the page stays where it is.
  const begun = (code: string, device: string, address = '') => {
    setOpen(null)
    setCombining(false)
    setApart(null)
    const own = [...data.ports, ...data.bonds].find((d) => d.name === device)
    const moves = address && own && own.address.split('/')[0] === location.hostname && address.split('/')[0].trim() !== location.hostname
    if (moves) setMoving({ url: at(address), code })
    else { setWaiting(true); setTimeout(reload, 1500) }
  }
  const free = data.ports.filter((p) => !p.bond)

  return (
    <section class="pn c">
      <h2>Network</h2>
      {data.error && !data.changing && <div class="note er" role="alert"><b>The old settings are back.</b> {data.error}</div>}
      {data.changing && !moving && <Trying data={data} lost={!!error} done={reload} />}
      <Name data={data} changed={reload} />
      {!data.ports.length && <p class="mut">No wired network port was found.</p>}
      <div class="rows">
        {data.bonds.map((b) => (
          <div key={b.name} class="r">
            <div class="grow">
              <b>{b.name}</b> {b.connected ? <Chip kind="ok">{b.speed ? rate(b.speed) : 'Connected'}</Chip> : <Chip>No connection</Chip>} {data.via === b.name && <Chip>This page</Chip>}
              <p class="mut sm">{b.ports.join(' and ')} combined, {b.mode === 'speed' ? 'for more total speed' : 'so that one cable may fail'}</p>
              {b.connected && <p class="mut sm">{describe(b)}</p>}
              {b.mac && <p class="mut sm">MAC address {b.mac}. Your router knows the combined ports by this one.</p>}
              {b.no_lacp && <p class="note wa sm">The switch isn’t set up for this, so only one cable carries traffic. Turn on link aggregation (LACP, 802.3ad) for these ports on the switch.</p>}
            </div>
            <button type="button" class="b" disabled={data.changing} aria-label={'Change ' + b.name} onClick={() => setOpen(b)}>Change address</button>
            <button type="button" class="b" disabled={data.changing} aria-label={'Take apart ' + b.name} onClick={() => setApart(b)}>Take apart</button>
          </div>
        ))}
        {data.ports.map((p) => (
          <div key={p.name} class="r">
            <div class="grow">
              <b>{p.name}</b> {p.cable ? <Chip kind="ok">{p.speed ? rate(p.speed) : 'Connected'}</Chip> : <Chip>No cable</Chip>} {data.via === p.name && <Chip>This page</Chip>}
              {p.bond ? <p class="mut sm">Part of {p.bond}</p> : p.connected && <p class="mut sm">{describe(p)}</p>}
              <p class="mut sm">{p.mac && `MAC address ${p.mac}`}{p.driver && `. Driver ${p.driver}`}</p>
            </div>
            {!p.bond && <button type="button" class="b" disabled={data.changing} aria-label={'Change ' + p.name} onClick={() => setOpen(p)}>Change address</button>}
          </div>
        ))}
      </div>
      {free.length > 1 && (
        <div class="r">
          <p class="mut sm grow">Two or more ports can work as one, to stay connected when a cable fails or for more total speed.</p>
          <button type="button" class="b" disabled={data.changing} onClick={() => setCombining(true)}>Combine ports</button>
        </div>
      )}
      {open && <Change device={open} linked={data.linked} close={() => setOpen(null)} begun={(code, address) => begun(code, open.name, address)} />}
      {combining && <Combine ports={free} via={data.via} linked={data.linked} close={() => setCombining(false)} begun={(code, ports, address) => begun(code, ports.includes(data.via ?? '') ? data.via! : '', address)} />}
      {apart && (
        <Dialog title={'Take apart ' + apart.name} close={() => setApart(null)}>
          <Form ok="Take apart" busy="Changing" onCancel={() => setApart(null)} run={async () => begun((await post<{ code: string }>('/network/split', { bond: apart.name })).code, apart.name)}>
            <p>{apart.ports.join(' and ')} work on their own again, each with an address from your router.</p>
            <Linked linked={data.linked} />
            <p class="mut sm">If nobody keeps the change within two minutes, the ports are combined again.</p>
          </Form>
        </Dialog>
      )}
      {moving && <Moving {...moving} close={() => { setMoving(null); setWaiting(true); reload() }} />}
    </section>
  )
}

const rate = (mbit: number) => mbit < 1000 ? `${mbit} Mbit/s` : `${mbit / 1000} Gbit/s`

function describe(a: Address) {
  return `${a.address || 'No address'}, ${a.automatic ? 'given by your router' : 'fixed'}${a.gateway ? `. Router ${a.gateway}` : ''}${a.dns ? `. DNS server ${a.dns}` : ''}`
}

function Name({ data, changed }: { data: Network; changed: () => void }) {
  const [open, setOpen] = useState(false)
  const [name, setName] = useState(data.hostname)
  const [renamed, setRenamed] = useState('')
  const wanted = name.trim().toLowerCase()
  // The page was opened at the old .local name, which is gone now.
  const gone = renamed !== '' && location.hostname.endsWith('.local')
  const there = `${location.protocol}//${renamed}.local${location.port ? ':' + location.port : ''}/#/system/network`
  return (
    <>
      <div class="r">
        <p class="grow">This machine is called <b>{data.hostname}</b>. On your network, <b>{data.name ?? data.hostname + '.local'}</b> opens it.</p>
        <button type="button" class="b" onClick={() => { setName(data.hostname); setOpen(true) }}>Change name</button>
      </div>
      {gone && <div class="note wa" role="alert">This page was opened under the old name. Go on at <a href={there}>{renamed}.local</a>, and sign in again there.</div>}
      {open && (
        <Dialog title="Name of this machine" close={() => setOpen(false)}>
          <Form ok="Change name" busy="Changing" disabled={!wanted || wanted === data.hostname} onCancel={() => setOpen(false)} run={async () => {
            const r = await put<{ name: string }>('/network/name', { name: wanted })
            setOpen(false)
            setRenamed(r.name)
            say('This machine is now ' + r.name)
            // The network takes a moment to learn the new name.
            setTimeout(changed, 1500)
          }}>
            <Field label="Name" value={name} set={setName} help="Small letters, digits and hyphens." />
            {wanted && wanted !== data.hostname && <>
              <p>It will be at <b>{wanted}.local</b>. {data.hostname}.local stops working, so change it in bookmarks and apps that use it.</p>
              <ul class="mut sm">
                <li>The IP address stays the same.</li>
                <li>A domain of your own, HTTPS and passkeys keep working.</li>
                <li>Your router shows the new name once the machine next renews its address, or after a restart.</li>
                <li>An authenticator app keeps showing the old name. Its codes still work.</li>
                {data.live && <li>halOS runs without being installed, so a restart brings the name “halos” back. Installing keeps the new name.</li>}
              </ul>
            </>}
          </Form>
        </Dialog>
      )}
    </>
  )
}

/** A change that waits to be kept. Reaching this page to press the button shows that it works. */
function Trying({ data, lost, done }: { data: Network; lost: boolean; done: () => void }) {
  const p = data.pending
  const [left, setLeft] = useState(p?.seconds_left ?? null)
  useEffect(() => setLeft(p?.seconds_left ?? null), [data])
  useEffect(() => {
    const t = setInterval(() => setLeft((s) => s && s - 1), 1000)
    return () => clearInterval(t)
  }, [])
  if (lost) {
    return <div class="note wa" role="alert"><b>halOS doesn’t answer.</b> Wait: the old settings come back by themselves within two minutes. If the address changed, try {data.name ? <a href={'http://' + data.name}>{data.name}</a> : 'the address on the machine’s display'}.</div>
  }
  if (!p?.ready) return <div class="note" role="status"><span class="spin" /> Putting the new settings in use</div>
  return (
    <div class="note wa" role="status">
      <b>The new settings are in use. Keep them?</b> {left !== null && `The old ones come back in ${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}.`}
      <div class="r">
        <Btn kind="p" run={async () => { await post('/network/keep/' + p.code); done(); say('The new settings are kept') }}>Keep</Btn>
        <Btn run={async () => { await post('/network/undo'); done(); say('The old settings are back') }}>Go back</Btn>
      </div>
    </div>
  )
}

function at(address: string) {
  const port = location.protocol === 'http:' && location.port ? ':' + location.port : ''
  return `http://${address.split('/')[0].trim()}${port}`
}

/** What a new address means for lead and worker machines. */
function Linked({ linked }: { linked: Network['linked'] }) {
  const { workers, lead } = linked
  if (lead) return <p class="note wa sm">This machine works for {lead}. If its address changes and {lead} stops finding it, open Machines on {lead}, choose Manage and give the new address.</p>
  if (!workers) return null
  return <p class="note wa sm">This machine leads {workers === 1 ? 'a worker' : workers + ' workers'}. If its address changes, {workers === 1 ? 'the worker doesn’t' : 'each worker doesn’t'} answer it until you allow the new address on that worker’s own page.</p>
}

function AddressFields(p: { value: Wanted; set: (v: Wanted) => void }) {
  const { automatic, address, gateway, dns } = p.value
  const set = (v: Partial<Wanted>) => p.set({ ...p.value, ...v })
  return (
    <>
      <label class="f">How this machine gets its address<select class="in" value={automatic ? 'auto' : 'fixed'} onChange={(e) => set({ automatic: e.currentTarget.value === 'auto' })}>
        <option value="auto">Automatic, from your router</option>
        <option value="fixed">A fixed address</option>
      </select></label>
      {automatic
        ? <p class="mut sm">The address can change. If this page stops answering, the new one is on the machine’s own display and in your router’s list of devices.</p>
        : <>
          <Field label="Address" value={address} set={(address) => set({ address })} placeholder="192.168.1.20/24" help="With its size at the end, mostly /24. Pick one that your router doesn’t give to other devices." />
          <Field label="Router" required={false} value={gateway} set={(gateway) => set({ gateway })} placeholder="192.168.1.1" help="Leave it empty for a cable straight to another machine." />
          <Field label="DNS server" required={false} value={dns} set={(dns) => set({ dns })} help="Leave it empty to use the router." />
          <p class="mut sm">If you use HTTPS, point your name at the new address too.</p>
        </>}
    </>
  )
}

interface Wanted { automatic: boolean; address: string; gateway: string; dns: string }

const UNDONE = 'If nobody keeps the change within two minutes, the old settings come back by themselves.'

function Change({ device, linked, close, begun }: { device: Port | Bond; linked: Network['linked']; close: () => void; begun: (code: string, address: string) => void }) {
  const [wanted, setWanted] = useState<Wanted>({ automatic: device.automatic, address: device.address, gateway: device.gateway, dns: device.dns === device.gateway ? '' : device.dns })
  const run = async () => {
    const r = await put<{ code: string }>('/network', { device: device.name, ...wanted })
    begun(r.code, wanted.automatic ? '' : wanted.address)
  }
  return (
    <Dialog title={'Address of ' + device.name} close={close}>
      <Form ok="Change" busy="Changing" run={run} onCancel={close}>
        <AddressFields value={wanted} set={setWanted} />
        <Linked linked={linked} />
        <p class="mut sm">{UNDONE}</p>
      </Form>
    </Dialog>
  )
}

const MODES: [BondMode, string, string][] = [
  ['failover', 'Keep working if one cable fails', 'Works with any switch or router. One port carries everything, and another takes over.'],
  ['speed', 'More total speed', 'Your switch must support link aggregation (LACP, 802.3ad) and have it turned on for these ports. One download doesn’t get faster: several at once do.'],
]

function Combine({ ports, via, linked, close, begun }: { ports: Port[]; via: string | null; linked: Network['linked']; close: () => void; begun: (code: string, ports: string[], address: string) => void }) {
  const [chosen, setChosen] = useState<string[]>(ports.filter((p) => p.cable).map((p) => p.name))
  const [mode, setMode] = useState<BondMode>('failover')
  // A fixed address of one of the ports is likely the one to go on with.
  const fixed = ports.find((p) => p.name === via && !p.automatic)
  const [wanted, setWanted] = useState<Wanted>({ automatic: !fixed, address: fixed?.address ?? '', gateway: fixed?.gateway ?? '', dns: fixed && fixed.dns !== fixed.gateway ? fixed.dns : '' })
  const speeds = new Set(ports.filter((p) => chosen.includes(p.name) && p.speed).map((p) => p.speed))
  const run = async () => {
    const r = await post<{ code: string }>('/network/bond', { ports: chosen, mode, ...wanted })
    begun(r.code, chosen, wanted.automatic ? '' : wanted.address)
  }
  return (
    <Dialog title="Combine ports" close={close}>
      <Form ok="Combine" busy="Combining" run={run} onCancel={close} disabled={chosen.length < 2}>
        <div role="group" aria-label="Ports">
          {ports.map((p) => (
            <label key={p.name} class="radio"><input type="checkbox" checked={chosen.includes(p.name)} onChange={(e) => setChosen(e.currentTarget.checked ? [...chosen, p.name] : chosen.filter((n) => n !== p.name))} />
              <span class="fill">{p.name}</span><span class="mut sm">{p.cable ? p.speed ? rate(p.speed) : 'connected' : 'no cable'}</span></label>
          ))}
        </div>
        {speeds.size > 1 && <p class="note wa sm">These ports have different speeds. Ports of the same speed work best together.</p>}
        <div role="radiogroup" aria-label="What for">
          {MODES.map(([m, name, text]) => (
            <label key={m} class="radio"><input type="radio" name="mode" checked={mode === m} onChange={() => setMode(m)} /><span class="fill"><b>{name}</b><br /><span class="mut sm">{text}</span></span></label>
          ))}
        </div>
        <AddressFields value={wanted} set={setWanted} />
        <Linked linked={linked} />
        <p class="mut sm">{UNDONE} If this machine starts from the network, leave the port it starts from on its own.</p>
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
