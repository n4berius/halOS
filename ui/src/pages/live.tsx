// halOS started without being installed, from the network or a USB drive: says what a restart would
// lose, and puts models and settings, or halOS itself, on a drive.
import { useEffect, useRef, useState } from 'preact/hooks'
import { post, type Live, type LiveDisk } from '../api'
import { bytes } from '../format'
import { ask, go, refresh, say, set, useGet, useStore } from '../store'
import { Bar, Dialog, Form, Wait } from '../ui'
import { Account } from './account'

type What = 'keep' | 'install'
type Job = (Live & { live: true })['job']

/** The whole page, for who started halOS to install it. */
export function InstallPage() {
  const [soon, setSoon] = useState(false)
  const { data, error, reload } = useGet<Live>('/live', '', soon ? 2000 : 15000)
  const state = data?.live ? data.job.state : 'none'
  useEffect(() => setSoon(state === 'running'), [state])
  useEffect(() => { if (data && !data.live) go('/dashboard') }, [data?.live])
  if (!data?.live) return <Wait error={error} retry={reload} />
  if (state === 'running') return <Working job={data.job} />
  if (state === 'done' && data.job.what === 'install') return <Installed />
  return (
    <section class="pn c" style={{ maxWidth: '640px' }}>
      <h2>Choose where halOS goes</h2>
      <p class="mut lead">halOS gets a drive of its own in this machine. You pick models and engines after that.</p>
      {state === 'failed' && <Failed job={data.job} />}
      <Pick what="install" cancel="Try halOS first" close={() => go('/dashboard')} begun={() => { setSoon(true); reload() }} />
    </section>
  )
}

function Working({ job }: { job: Job }) {
  // What the work said last. It also says when it waits for someone at the machine's display.
  const last = job.log.filter((l) => l.trim()).at(-1)
  return (
    <section class="pn c" role="status">
      <h2>{job.what === 'install' ? 'Installing halOS' : 'Moving models and settings to the drive'}</h2>
      <Bar part={null} label="Working on the drive" />
      {last && <p class="sm">{last}</p>}
      <p class="mut lead">{job.what === 'install' ? 'This takes a few minutes. Leave the machine on.' : 'Chat and connected apps stop for a moment, and this page may reconnect. Leave the machine on.'} If a screen is connected, look at it: a machine without a TPM chip shows its recovery key there and waits until someone presses Enter.</p>
    </section>
  )
}

function Installed() {
  const { session } = useStore()
  return (
    <section class="pn c" role="status">
      <h2>halOS is installed</h2>
      <p class="mut lead">Take the USB drive out if you used one, then restart. The machine has to start from its own drive now. {session!.open ? 'The page then asks you to choose the password for halos_admin. If you kept settings that have one, sign in with that.' : 'Then sign in as halos_admin with your password.'}</p>
      <div class="r"><button type="button" class="b p" onClick={() => ask({ title: 'Restart the machine?', text: 'Take the USB drive out first, if you used one. This page opens again when the machine is back, unless it gets another address. The address is on its screen.', ok: 'Restart', run: async () => { await post('/system/power', { action: 'restart' }); set({ power: 'restart' }) } })}>Restart</button></div>
    </section>
  )
}

function Failed({ job }: { job: Job }) {
  return <div class="note er" role="alert"><b>{job.what === 'install' ? 'halOS was not installed.' : 'Models and settings were not moved.'}</b>{job.log.filter((l) => l.trim()).slice(-12).map((l, i) => <div key={i} class="sm">{l}</div>)}</div>
}

export function LivePanel() {
  const [soon, setSoon] = useState(false)
  const { data, reload } = useGet<Live>('/live', '', soon ? 2000 : 15000)
  const [open, setOpen] = useState<What | 'password' | null>(null)
  const { session } = useStore()
  const state = data?.live ? data.job.state : 'none'
  const was = useRef(state)
  useEffect(() => {
    setSoon(state === 'running')
    if (was.current === 'running' && state === 'done' && data?.live && data.job.what === 'keep') say('Models and settings are on the drive now')
    was.current = state
  }, [state])
  if (!data?.live) return null
  const { job } = data
  if (state === 'running') return <Working job={job} />
  if (state === 'done' && job.what === 'install') return <Installed />
  return (
    <section class="pn c">
      <h2>halOS is running without being installed</h2>
      {data.in_memory
        ? <p class="lead"><b>A restart loses your models and settings.</b> They are in memory, which models you download also take up. Keep them on a drive, or install halOS.</p>
        : <p class="mut lead">Your models and settings are on the drive {data.disk} and stay after a restart. halOS itself still starts from the network or the USB drive until you install it.</p>}
      {session!.open && <p class="mut lead">No password is set, so everybody on your network can use and change this halOS.</p>}
      {state === 'failed' && <Failed job={job} />}
      <div class="r">
        <button type="button" class="b p" onClick={() => setOpen('install')}>Install halOS</button>
        {data.in_memory && <button type="button" class="b" onClick={() => setOpen('keep')}>Keep models and settings on a drive</button>}
        {session!.open && <button type="button" class="b" onClick={() => setOpen('password')}>Choose a password</button>}
      </div>
      {open === 'password' && <Dialog title="Choose a password" close={() => setOpen(null)}><Account cancel={() => setOpen(null)} /></Dialog>}
      {open && open !== 'password' && <Dialog title={open === 'install' ? 'Install halOS' : 'Keep models and settings on a drive'} close={() => setOpen(null)}>
        <Pick what={open} close={() => setOpen(null)} begun={() => { setOpen(null); setSoon(true); reload(); refresh() }} />
      </Dialog>}
    </section>
  )
}

const HAS: Record<LiveDisk['has'], string> = { nothing: 'Empty', data: 'Has data on it', halos: 'Has halOS on it', models: 'Has halOS models on it' }

function Pick({ what, cancel, close, begun }: { what: What; cancel?: string; close: () => void; begun: () => void }) {
  const { data, error, reload } = useGet<{ disks: LiveDisk[] }>('/live/disks')
  const [name, setName] = useState('')
  const [fresh, setFresh] = useState(false)
  const [sure, setSure] = useState(false)
  const [code, setCode] = useState('')
  const disk = data?.disks.find((d) => d.name === name)
  const erase = !!disk && (disk.has !== 'halos' || fresh)
  // An install replaces the halOS on the drive, also when the models and settings on it stay.
  const coded = !!disk && (erase || what === 'install')
  const run = async () => {
    await post('/live/begin', { what, disk: name, keep: !erase, erase, ...(coded && { code }) })
    begun()
  }
  return (
    <>
      {!data ? <Wait error={error} retry={reload} /> : !data.disks.length ? <><p class="mut">halOS found no internal drive of 100 GB or more.</p><div class="r end"><button type="button" class="b" onClick={close}>{cancel ?? 'Close'}</button></div></> : (
        <Form ok={erase ? what === 'install' ? 'Erase and install' : 'Erase and use' : what === 'install' ? 'Install' : 'Use this drive'} busy="Starting" danger={erase} disabled={!disk || (erase && !sure) || (coded && code.length !== 4)} run={run} onCancel={close} cancel={cancel}>
          <div role="radiogroup" aria-label="Drive">
            {data.disks.map((d) => (
              <label key={d.name} class="radio"><input type="radio" name="disk" checked={d.name === name} onChange={() => { setName(d.name); setFresh(false); setSure(false) }} /><span class="fill"><b>{d.model}</b>, {bytes(d.bytes)}<br /><span class="mut sm">{HAS[d.has]} ({d.name})</span></span></label>
            ))}
          </div>
          {disk?.has === 'halos' && <div role="radiogroup" aria-label="What is on the drive">
            <label class="radio"><input type="radio" name="fresh" checked={!fresh} onChange={() => { setFresh(false); setSure(false) }} /><span class="fill">Keep the models and settings on it<br /><span class="mut sm">{what === 'install' ? 'The installed halOS uses them.' : 'They replace the ones you have now, and you sign in with the password they have.'}</span></span></label>
            <label class="radio"><input type="radio" name="fresh" checked={fresh} onChange={() => setFresh(true)} /><span class="fill">Erase it and start new</span></label>
          </div>}
          {erase && what === 'install' && <p class="mut sm">The installed halOS starts without the models, users and settings you have now.</p>}
          {erase && <label class="radio"><input type="checkbox" checked={sure} onChange={(e) => setSure(e.currentTarget.checked)} /><span class="fill">Erase everything on {disk.model}, {bytes(disk.bytes)}. This can’t be undone.</span></label>}
          {coded && <label class="c" style={{ gap: '6px' }}><b>Code on the machine’s display</b><input class="in" inputMode="numeric" autoComplete="off" maxLength={4} value={code} onInput={(e) => setCode(e.currentTarget.value.trim())} /><span class="mut sm">Four digits. They show that you are at the machine, so nobody else on your network can {erase ? 'erase it' : 'install over it'}.</span></label>}
        </Form>
      )}
    </>
  )
}
