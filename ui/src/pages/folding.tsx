// Settings, Folding@home: lending the graphics chip to research while nobody uses the machine (see
// crates/halosd/src/addons/folding.rs). Off until an admin turns it on.
import { useState } from 'preact/hooks'
import { post, put, type Folding } from '../api'
import { Installing, uninstall } from '../engine'
import { money, num } from '../format'
import { say, useGet } from '../store'
import { Btn, Field, Toggle, Wait } from '../ui'

const TIMES: [number, string][] = [[5, '5 minutes'], [15, '15 minutes'], [30, '30 minutes'], [60, '1 hour'], [240, '4 hours']]
/** What folding adds to the chip's use, in watts, until this machine has measured it. */
const WATTS = 100

export function FoldingPanel() {
  const { data, error, reload } = useGet<Folding>('/folding', '', 4000)
  return data ? <Panel f={data} reload={reload} /> : <Wait error={error} retry={reload} />
}

function Panel({ f, reload }: { f: Folding; reload: () => void }) {
  const [minutes, setMinutes] = useState(f.minutes)
  const [user, setUser] = useState(f.user)
  const [team, setTeam] = useState(f.team ? String(f.team) : '')
  const [passkey, setPasskey] = useState('')
  const [forget, setForget] = useState(false)
  if (!f.offered) return <section class="pn c"><h2>Folding@home</h2><p class="mut">This halOS has no Folding@home yet. It comes with an update.</p></section>
  const save = async (on: boolean) => {
    if (!/^\d*$/.test(team.trim())) throw new Error('The team number is digits only.')
    await put('/folding', { on, minutes, user, team: Number(team.trim()), passkey: passkey.trim() || (forget ? '' : null) })
    setPasskey('')
    setForget(false)
    reload()
  }
  // Turning it off works whatever is in the fields.
  const off = async () => {
    await put('/folding', { on: false, minutes: f.minutes, user: f.user, team: f.team, passkey: null })
    reload()
  }
  const fail = (e: unknown) => say(e instanceof Error ? e.message : String(e), true)
  const cost = (wh: number) => f.per_kwh === null ? null : money(wh / 1000 * f.per_kwh, f.currency)
  const round = WATTS * 730
  const fields = <>
    <label class="f">Start folding after nobody has used the machine for
      <select class="in" value={minutes} onChange={(e) => setMinutes(Number(e.currentTarget.value))}>
        {!TIMES.some(([n]) => n === minutes) && <option value={minutes}>{minutes} minutes</option>}
        {TIMES.map(([n, t]) => <option key={n} value={n}>{t}</option>)}
      </select></label>
    <Field label="Your name (optional)" value={user} set={setUser} placeholder="Anonymous" />
    <Field label="Team number (optional)" value={team} set={setTeam} placeholder="No team" />
    <Field label="Passkey (optional)" type="password" auto="off" value={passkey} set={setPasskey}
      placeholder={f.has_passkey && !forget ? 'Saved. Type to replace it' : 'From Folding@home, for bonus points'} help="Kept secret. It is never shown again." />
    {f.has_passkey && <label class="r nw"><input type="checkbox" checked={forget} onChange={(e) => setForget(e.currentTarget.checked)} /><span class="grow">Remove the saved passkey</span></label>}
  </>
  const head = (
    <div class="r nw"><div class="grow"><h2>Folding@home</h2><p class="mut" style={{ marginTop: '4px' }}>While nobody uses this machine, its graphics chip helps scientists study diseases such as cancer and Alzheimer’s.</p></div>
      <Toggle label="Folding@home" on={f.on} set={(on) => { (on ? save(true) : off()).catch(fail) }} /></div>
  )
  if (!f.on) return (
    <>
      <section class="pn c">
        {head}
        <p>It’s off. Nothing is running{f.installed ? '.' : ' or downloaded.'}</p>
        <p class="note">Chat and apps always come first. Folding stops when a request arrives.</p>
      </section>
      <section class="pn c">
        <h2>Before you turn it on</h2>
        <p><b>Electricity:</b> about {WATTS} W more while it folds. Around the clock that is about {num(round / 1000, 0)} kWh a month{cost(round) && <>, about <b>{cost(round)}</b> at your price of electricity</>}.</p>
        <p class="mut sm">An estimate from reviews of these computers. Once it has folded, halOS shows what the chip used. The fans will be louder. {f.per_kwh === null && <>Set your electricity price on <a href="#/reporting/costs">the costs page</a> to see it in money.</>}</p>
        <p><b>Outside software:</b> halOS downloads Folding@home, and Folding@home then downloads its own science programs. They run closed off from your models, chats and passwords, and reach the internet but not the private addresses of your network.</p>
      </section>
      <section class="pn c">
        {fields}
        <div class="r"><Btn kind="p" busy="Turning on" run={() => save(true)}>Turn on Folding@home</Btn>
          {f.installed && <button type="button" class="b d" onClick={() => uninstall('folding', 'Folding@home', reload)}>Uninstall</button>}</div>
      </section>
    </>
  )
  const paused = f.state === 'paused'
  const tomorrow = () => { const d = new Date(); d.setHours(24, 0, 0, 0); return Math.floor(d.getTime() / 1000) }
  const pause = async (until: number) => { await post('/folding/pause', { until }); reload() }
  return (
    <>
      <section class="pn c">
        {head}
        {!f.installed || f.installing ? <Installing id="folding" name="Folding@home" installing={f.installing} error={f.install_error} />
          : f.state === 'broken' ? <div class="note er">
            <p><b>Stopped.</b> Every piece of work failed on this machine, so halOS stopped folding instead of wasting more of Folding@home’s work. Its log is under <a href="#/system/logs">System, Logs</a>.</p>
            <div class="r"><Btn run={() => pause(0)}>Try again</Btn></div>
          </div>
            : !f.no_program && <p class="note"><Now f={f} /></p>}
        {f.no_program && <p class="note er"><b>Not folding.</b> Folding@home downloaded its science program, but the program doesn’t start on this machine. An update of halOS may be needed.</p>}
        {f.failed && <p class="note er">Folding@home didn’t start: {f.failed}</p>}
        {f.no_gpu && <p class="note wa">Folding@home found no graphics chip it can use, so it does nothing.</p>}
        {f.state === 'folding' && f.progress !== null && <div>
          <div class="r" style={{ justifyContent: 'space-between' }}><span>Piece of work</span><span>{Math.floor(f.progress * 100)} %</span></div>
          <div class="bar" style={{ marginTop: '6px' }}><div style={{ width: f.progress * 100 + '%' }} /></div>
        </div>}
        {f.watts !== null && <p>The chip uses <b>{num(f.watts, 0)} W</b> right now.</p>}
        <p>This month: <b>{num(f.month_wh / 1000, 1)} kWh</b>{cost(f.month_wh) && <>, about <b>{cost(f.month_wh)}</b></>}, and <b>{f.month_units}</b> {f.month_units === 1 ? 'piece' : 'pieces'} of work finished.</p>
        {f.state !== 'broken' && <div class="r">{paused
          ? <Btn run={() => pause(0)}>Fold again</Btn>
          : <Btn run={() => pause(tomorrow())}>Pause until tomorrow</Btn>}</div>}
      </section>
      <section class="pn c">
        <h2>Settings</h2>
        {fields}
        {f.sleeps && <p class="mut sm">“Sleep when idle” still frees the model’s memory. But while folding is on, the machine doesn’t rest and save power.</p>}
        {f.agent_world && <p class="mut sm">Agent World doesn’t stop folding. Both use the graphics chip while the character takes a turn, so each goes a bit slower.</p>}
        <div class="r"><Btn kind="p" run={async () => { await save(true); say('Saved') }}>Save</Btn>
          {f.installed && <button type="button" class="b d" onClick={() => uninstall('folding', 'Folding@home', reload)}>Uninstall</button>}</div>
      </section>
      <Account f={f} reload={reload} />
    </>
  )
}

const SITE = 'https://app.foldingathome.org'

/** Linking this machine to an account at Folding@home. */
function Account({ f, reload }: { f: Folding; reload: () => void }) {
  const [token, setToken] = useState('')
  const [name, setName] = useState(f.machine_name)
  const site = <a href={SITE} target="_blank" rel="noreferrer">Folding@home’s site</a>
  const link = async (token: string) => {
    await put('/folding/link', { token: token.trim(), name })
    setToken('')
    reload()
  }
  return (
    <section class="pn c">
      <h2>Your Folding@home account</h2>
      {f.account === 'linked' ? <>
        <p><b>Linked.</b> Your account on {site} shows this machine as <b>{f.machine_name}</b>, whenever it is folding.</p>
        {!f.user && <p class="note wa">Your work is still counted for “Anonymous”. Add your name under Settings above to get the points.</p>}
        <p class="note">halOS stays in charge. Folding still gives way to your own work, and pausing or changing settings on their site doesn’t stick. Use the settings here.</p>
        <p class="mut sm">To unlink, remove this machine on their site.</p>
      </> : f.account === 'waiting' ? <>
        <p><b>Waiting.</b> This machine links to your account the next time it folds.</p>
        <div class="r"><Btn run={() => link('')}>Cancel</Btn></div>
      </> : <>
        <p class="mut">Optional. See this machine among your machines on {site}.</p>
        {f.account === 'failed' && <p class="note er">Folding@home didn’t accept it. Copy a fresh token from their site and try again.</p>}
        <Field label="Account token" type="password" auto="off" value={token} set={setToken} placeholder="Copy it from your account on their site"
          help="halOS uses it once to link, then forgets it. Make a new token on their site afterwards: this machine stays linked." />
        <Field label="Name for this machine" value={name} set={setName} />
        <div class="r"><Btn kind="p" run={async () => { if (!token.trim()) throw new Error('Paste your account token first.'); await link(token) }}>Link</Btn></div>
      </>}
    </section>
  )
}

const Now = ({ f }: { f: Folding }) => {
  if (f.state === 'folding') return <><b>Folding now.</b> It stops when someone sends a request.</>
  if (f.state === 'paused') return <><b>Paused</b> until {new Date(f.paused_until * 1000).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' })}.</>
  if (f.state === 'offline') return <><b>Off.</b> This machine is on a network without internet, as set in halOS Nexus.</>
  if (f.state === 'starting') return <><b>Getting ready.</b> Fetching a piece of work can take a few minutes.</>
  if (f.state === 'busy') return <><b>Waiting.</b> The machine is busy with something else.</>
  return <><b>Waiting</b> until nobody has used the machine for a while.</>
}
