// A reverse proxy in front of halOS: which addresses are believed when they say who their visitor is.
import { useState } from 'preact/hooks'
import { put, type Proxy } from '../api'
import { say, useGet } from '../store'
import { isMain } from '../tour'
import { Chip, Dialog, Field, Form, Wait } from '../ui'

export function ProxyPanel() {
  const { data, error, reload } = useGet<Proxy>('/proxy')
  const [open, setOpen] = useState(false)
  if (!data) return <Wait error={error} retry={reload} />
  const on = data.addresses.length > 0
  const seen = data.seen
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h2>Reverse proxy</h2>{on && <Chip kind="ok">On</Chip>}</div>
          {on
            ? <p class="mut sm lead">halOS believes what {data.addresses.join(', ')} {data.addresses.length === 1 ? 'says' : 'say'} about visitors.{data.address && ` People open it at ${data.address}.`}</p>
            : <p class="mut sm lead">Only if you run Caddy, nginx, Traefik or another proxy in front of halOS. List it here, so that halOS sees who is really asking. <a href="#/help/proxy">How to set up the proxy</a></p>}
        </div>
        {isMain() && <button type="button" class="b" onClick={() => setOpen(true)}>{on ? 'Change proxy' : 'Add a proxy'}</button>}
      </div>
      {!isMain() && <p class="mut sm">Only halos_admin can change this.</p>}
      {seen?.headers && !seen.listed && <p class="note wa sm">This page reached halOS through something at <b>{seen.peer}</b> that isn’t listed. If it is your proxy, add that address.</p>}
      {seen?.listed && <p class="mut sm">This page came through {seen.peer}, and halOS sees you as {seen.visitor}.</p>}
      {open && <Setup now={data} close={() => setOpen(false)} done={() => { setOpen(false); reload(); say('Saved') }} />}
    </section>
  )
}

function Setup({ now, close, done }: { now: Proxy; close: () => void; done: () => void }) {
  const [addresses, setAddresses] = useState(now.addresses.join(', '))
  const [standard, setStandard] = useState(now.standard)
  const [address, setAddress] = useState(now.address)
  const run = async () => {
    await put('/proxy', { addresses: addresses.split(/[\s,]+/).filter(Boolean), standard, address })
    done()
  }
  return (
    <Dialog title="Reverse proxy" close={close}>
      <Form ok="Save" busy="Saving" run={run} onCancel={close}>
        <Field label="Address of your proxy" value={addresses} set={setAddresses} placeholder="192.168.1.5" help="The address the proxy connects from. Several are separated by commas. A small range such as 10.0.0.0/24 works too. Leave it empty to believe no proxy." focus />
        <label class="f">Headers it sends<select class="in" value={standard ? 'forwarded' : 'x'} onChange={(e) => setStandard(e.currentTarget.value === 'forwarded')}>
          <option value="x">X-Forwarded-For, -Proto and -Host (usual)</option>
          <option value="forwarded">Forwarded</option>
        </select></label>
        <Field label="HTTPS address at the proxy, for passkeys" value={address} set={setAddress} placeholder="https://ai.example.org" help="Optional. An account with a passkey for this name no longer signs in with its password on the web page. HTTPS set up in halOS itself comes first." />
        <p class="mut sm">List only your proxy. Whoever is at a listed address can claim to be anybody, also somebody in your own network. <a href="#/help/proxy" onClick={close}>How to set up the proxy</a></p>
      </Form>
    </Dialog>
  )
}
