// Updates of halOS and the engines, and the performance modes.
import { useEffect, useRef, useState } from 'preact/hooks'
import { post, put, type PowerModes, type Update, type Updates } from '../api'
import { web } from '../format'
import { ask, refresh, say, useGet } from '../store'
import { isMain } from '../tour'
import { Btn, Chip, Dialog, Form, Toggle, Wait } from '../ui'

export const day = (t: number) => new Date(t * 1000).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })
// What a datetime-local field takes: this browser's time, without a zone.
const local = (t: Date) => new Date(t.getTime() - t.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
const tonight = () => { const t = new Date(); t.setDate(t.getDate() + 1); t.setHours(3, 0, 0, 0); return local(t) }

export function UpdatesPanel({ only }: { only?: string }) {
  const { data, error, reload } = useGet<Updates>('/updates', '', 3000)
  const [open, setOpen] = useState<Update | null>(null)
  const [pick, setPick] = useState<Update | null>(null)
  // What an old look found isn't news. Without the internet the date of the last one stays.
  const looked = useRef(false)
  useEffect(() => {
    if (!data || looked.current) return
    looked.current = true
    if (Date.now() / 1000 - (data.checked ?? 0) > 600) post('/updates/check').then(reload, () => {})
  }, [data])
  if (!data) return <Wait error={error} retry={reload} />
  const items = data.items.filter((u) => (!only || u.id === only) && !(u.id === 'halos' && data.live))
  return (
    <section class="pn c" data-tour="updates">
      <div class="r"><div class="grow"><h2>Updates</h2><p class="mut sm">{data.checked ? 'Last checked ' + day(data.checked) + '.' : 'Not checked since the last start.'} {data.live ? 'halOS itself has no updates until you install it.' : data.auto_patches ? 'Only security patches install by themselves.' : 'Nothing installs by itself.'}</p></div>
        <Btn busy="Checking" run={async () => { await post('/updates/check'); reload(); say('Checked for updates') }}>Check now</Btn></div>
      <div class="rows">
        {items.map((u) => {
          const next = u.available ?? u.downloaded
          // Nothing to update until it is installed again, under Engines.
          if (u.uninstalled) return <div key={u.id} class="r"><div class="grow r"><b>{u.name}</b><Chip>Uninstalled</Chip></div></div>
          return (
            <div key={u.id} class="r">
              <div class="grow">
                <div class="r"><b>{u.name} {u.version}</b>{next ? <Chip kind="in2">{(u.patch ? 'Security patch ' : '') + next + (u.available ? ' is out' : ' is ready')}</Chip> : data.checked ? <Chip kind="ok">Up to date</Chip> : <Chip>Not checked yet</Chip>}</div>
                {u.restart_at && <p class="sm">Restarts into it {day(u.restart_at)}.</p>}
                {u.busy ? <p class="mut sm"><span class="spin" /> {u.message}. You can keep working.</p> : u.message && <p class="err sm">{u.message}</p>}
              </div>
              {web(u.notes_url) && <a href={web(u.notes_url)} target="_blank" rel="noreferrer">{u.patch ? 'What it fixes' : 'What’s new'}</a>}
              {u.restart_at && <Btn label={'Cancel the restart of ' + u.name} run={async () => { await post(`/updates/${u.id}/cancel`); reload() }}>Cancel restart</Btn>}
              {u.previous && !u.busy && (u.id !== 'halos' || isMain()) && <button type="button" class="b" aria-label={`Go back to ${u.name} ${u.previous}`} onClick={() => ask({
                title: `Go back to ${u.name} ${u.previous}?`,
                text: u.id === 'halos'
                  ? 'The machine restarts into the earlier version. Models, users and API keys stay. The halos_admin password and the network address go back to what they were before the update.'
                  : `${u.name} restarts, so replies being written then stop. Your models and settings stay.`,
                ok: 'Go back',
                run: async () => { await post(`/updates/${u.id}/back`); reload(); await refresh() },
              })}>Go back to {u.previous}</button>}
              {u.id !== 'halos' && !u.busy && <button type="button" class="b" aria-label={'Choose a version of ' + u.name} onClick={() => setPick(u)}>Choose version</button>}
              {next && !u.busy && <button type="button" class="b p" aria-label={'Update ' + u.name} onClick={() => setOpen(u)}>{u.restart_at ? 'Change' : 'Update'}</button>}
            </div>
          )
        })}
      </div>
      {!data.live && (!only || only === 'halos') && (
        <div class="r">
          <div class="grow"><b>Install security patches by themselves</b><p class="mut sm">They bring Fedora’s security fixes and no new features. halOS downloads one when it is out and restarts at 3 in the night, which stops replies being written then. New versions still wait for you.</p></div>
          <Toggle on={data.auto_patches} label="Install security patches by themselves" set={(on) => put('/updates/patches', { on }).then(reload, (e) => say(e.message, true))} />
        </div>
      )}
      {open && <Install u={open} close={() => setOpen(null)} done={reload} />}
      {pick && <Versions u={pick} close={() => setPick(null)} done={reload} />}
    </section>
  )
}

/** Restart now or at a time. `at` is what the time field holds, or null for now. */
export function WhenFields({ now, at, set }: { now: string; at: string | null; set: (at: string | null) => void }) {
  return (
    <>
      <div>
        <label class="radio"><input type="radio" name="when" checked={at === null} onChange={() => set(null)} /><span class="fill">{now}</span></label>
        <label class="radio"><input type="radio" name="when" checked={at !== null} onChange={() => set(tonight())} /><span class="fill">Restart at a time I choose</span></label>
      </div>
      {at !== null && <label class="c" style={{ gap: '6px' }}><b>Restart at</b><input class="in" type="datetime-local" required min={local(new Date())} value={at} onInput={(e) => set(e.currentTarget.value)} /></label>}
    </>
  )
}
export const seconds = (at: string) => Math.floor(new Date(at).getTime() / 1000)

export function Install({ u, close, done }: { u: Update; close: () => void; done: () => void }) {
  const [later, setLater] = useState(false)
  const [at, setAt] = useState(tonight)
  const next = u.available ?? u.downloaded
  const system = u.id === 'halos'
  const run = async () => {
    await post(`/updates/${u.id}/install`, later ? { at: seconds(at) } : {})
    close()
    done()
    await refresh()
    say(later ? 'halOS downloads it now and restarts at the time you chose' : 'Update started')
  }
  return (
    <Dialog title={`Update ${u.name} to ${next}`} close={close}>
      <p class="mut">{u.patch && 'It brings Fedora’s security fixes and changes nothing else in halOS. '}{system ? 'The machine restarts to finish. The version you have now stays on the drive, in case you want to go back.' : `${u.name} restarts to finish, so replies being written then stop. Your models and settings stay.`} {web(u.notes_url) && <a href={web(u.notes_url)} target="_blank" rel="noreferrer">{u.patch ? 'What it fixes' : 'What’s new'}</a>}</p>
      <Form ok={later ? 'Download and restart later' : 'Download and restart'} busy="Starting" run={run} onCancel={close}>
        <WhenFields now="Restart as soon as it is downloaded" at={later ? at : null} set={(t) => { setLater(t !== null); if (t !== null) setAt(t) }} />
      </Form>
    </Dialog>
  )
}

/** Any version halOS's maker approved, older ones included. */
export function Versions({ u, close, done }: { u: Update; close: () => void; done: () => void }) {
  const [to, setTo] = useState(u.version)
  const [later, setLater] = useState(false)
  const [at, setAt] = useState(tonight)
  const all = u.versions.includes(u.version) ? u.versions : [u.version, ...u.versions]
  const run = async () => {
    await post(`/updates/${u.id}/install`, { version: to, ...(later ? { at: seconds(at) } : {}) })
    close()
    done()
    await refresh()
    say(later ? 'halOS downloads it now and restarts at the time you chose' : `Changing to ${u.name} ${to}`)
  }
  return (
    <Dialog title={'Versions of ' + u.name} close={close}>
      <p class="mut">Only versions halOS’s maker has approved are here. The one you choose stays until you choose another: engines never update by themselves.</p>
      <div>
        {all.map((v) => <label key={v} class="radio"><input type="radio" name="version" checked={to === v} onChange={() => setTo(v)} /><span class="fill">{v}</span>{v === u.version && <Chip kind="ok">Runs now</Chip>}</label>)}
      </div>
      {all.length === 1 ? <><p class="mut sm">This is the only approved version so far.</p><div class="r end"><button type="button" class="b" onClick={close}>Close</button></div></> : <Form ok={later ? 'Download and restart later' : 'Download and restart'} busy="Starting" disabled={to === u.version} run={run} onCancel={close}>
        {to !== u.version && <><p class="mut sm">{u.name} restarts, so replies being written then stop. Your models stay. If your settings don’t work with that version, nothing changes and halOS says why.</p>
          <WhenFields now="Restart as soon as it is downloaded" at={later ? at : null} set={(t) => { setLater(t !== null); if (t !== null) setAt(t) }} /></>}
      </Form>}
    </Dialog>
  )
}

export function PowerPanel() {
  const { data, error, reload } = useGet<PowerModes>('/power', '', 5000)
  if (!data) return <Wait error={error} retry={reload} />
  const watts = (m: PowerModes['modes'][0]) => m.limit_watts ? `Up to ${Math.round(m.limit_watts)} W` : m.measured_watts ? `Up to ${Math.round(m.measured_watts)} W measured here` : 'Not measured yet'
  return (
    <section class="pn c">
      <div><h2>Performance mode</h2><p class="mut sm">How much power the whole machine may use. It changes at once, without a restart.{data.watts ? ` Now using ${Math.round(data.watts)} W.` : ''}</p></div>
      {data.modes.length ? (
        <div style={{ display: 'grid', gap: '12px', gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))' }}>
          {data.modes.map((m) => (
            <button key={m.id} type="button" class="pick" aria-pressed={data.mode === m.id} onClick={() => put('/power', { mode: m.id }).then(() => { reload(); say(m.name + ' mode is on') }, (e) => say(e.message, true))}>
              <span class="r"><b>{m.name}</b>{m.recommended && <Chip kind="ok">Recommended</Chip>}</span>
              <span class="mut sm">{m.text}</span>
              <b class="sm">{watts(m)}</b>
            </button>
          ))}
        </div>
      ) : <p class="mut">This machine doesn’t let the system choose. Its own setup screen may have a power setting.</p>}
    </section>
  )
}
