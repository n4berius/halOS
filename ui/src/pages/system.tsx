import { useState } from 'preact/hooks'
import { post, type System } from '../api'
import { duration, web } from '../format'
import { ask, isAdmin, refresh, set, useGet, useStore } from '../store'
import { Btn, Chip, Copy, Dialog, Field, Tabs, Wait } from '../ui'
import { Account } from './account'
import { AutoBackupPanel, BackupPanel } from './backup'
import { HttpsPanel } from './https'
import { ProxyPanel } from './proxy'
import { LogsPanel } from './logs'
import { PoolPanel } from './machines'
import { MailPanel } from './mail'
import { NetworkPanel } from './network'
import { PhonePanel } from './phone'
import { WebhookPanel } from './webhook'
import { SignInPanel } from './signin'
import { SshPanel } from './ssh'
import { GlancePanel } from './core'
import { SelfTestPanel } from './selftest'
import { PowerPanel, UpdatesPanel } from './updates'

const TABS: [string, string][] = [['general', 'General'], ['updates', 'Updates'], ['network', 'Network'], ['signin', 'Sign-in'], ['alerts', 'Alerts'], ['backup', 'Backup and recovery'], ['test', 'Self-test'], ['logs', 'Logs']]

export function SystemPage({ sub }: { sub: string[] }) {
  const { session } = useStore()
  const { data: s, error, reload } = useGet<System>('/system', '', 60000)
  const tab = TABS.some(([id]) => id === sub[0]) ? sub[0] : 'general'
  const name = s?.hostname ?? 'halos'
  return (
    <>
      <Tabs base="/system" now={tab} label="System sections" items={TABS} />
      <div class="flow">
        {tab === 'general' && <>
          {s ? <About s={s} /> : <Wait error={error} retry={reload} />}
          <PowerPanel />
          <PoolPanel />
          <PowerOff />
        </>}
        {tab === 'updates' && <UpdatesPanel />}
        {tab === 'test' && <SelfTestPanel />}
        {tab === 'logs' && <LogsPanel />}
        {tab === 'network' && <><NetworkPanel /><HttpsPanel /><ProxyPanel /></>}
        {tab === 'signin' && <>
          <SignInPanel />
          <section class="pn c"><h2>{session!.open ? 'Choose a password' : 'Change your password'}</h2><Account /></section>
          <SshPanel />
          {isAdmin() && <GlancePanel />}
        </>}
        {tab === 'alerts' && <><PhonePanel /><MailPanel /><WebhookPanel /></>}
        {tab === 'backup' && <>
          <Recovery name={name} />
          <BackupPanel name={name} />
          <AutoBackupPanel />
          <section class="pn c"><h2>If you lose access</h2><p class="mut lead">Plug in a screen and keyboard. The menu on the machine can fix the network, set a new halos_admin password, remove its passkeys and restart it.</p></section>
        </>}
      </div>
    </>
  )
}

function About({ s }: { s: System }) {
  return (
    <>
      <section class="pn c">
        <h2>{s.name}</h2>
        <dl class="rows">
          {([
            ['Processor', s.chip],
            ['Memory', <>{s.memory_gib} GB installed, {Math.round(s.usable_gib)} GB usable</>],
            ['GPU', s.gpu.present ? <>{s.gpu.name} {s.gpu.supported ? <Chip kind="ok">Ready</Chip> : <Chip kind="wa">Not supported</Chip>}</> : 'Not found'],
            ['NPU', s.npu.present ? <Chip kind="ok">Ready</Chip> : 'Not found'],
          ] as const).map(([k, v]) => <div key={k} class="r"><dt class="mut" style={{ width: '110px' }}>{k}</dt><dd class="fill">{v}</dd></div>)}
        </dl>
      </section>
      <section class="pn c">
        <h2>halOS</h2>
        <dl class="rows">
          {([
            ['Version', s.version],
            ['Name', <>{s.hostname} <a href="#/system/network">Change</a></>],
            ['Running for', duration(s.uptime_s)],
            ['Addresses', s.addresses.length ? s.addresses.map((a) => <div key={a}><a href={web(a)}>{a}</a></div>) : 'Not on a network'],
          ] as const).map(([k, v]) => <div key={k} class="r"><dt class="mut" style={{ width: '110px' }}>{k}</dt><dd class="fill">{v}</dd></div>)}
        </dl>
      </section>
    </>
  )
}

function PowerOff() {
  const power = (action: 'restart' | 'shutdown') => async () => {
    await post('/system/power', { action })
    set({ power: action })
  }
  return (
    <section class="pn c">
      <h2>Power</h2>
      <p class="mut">Everyone using this machine loses their connection. Models, settings and keys stay as they are.</p>
      <div class="r">
        <button type="button" class="b" onClick={() => ask({ title: 'Restart the machine?', text: 'Chat and connected apps stop for a few minutes while it starts again. Downloads continue afterward.', ok: 'Restart', run: power('restart') })}>Restart</button>
        <button type="button" class="b d" onClick={() => ask({ title: 'Shut down the machine?', text: 'You need to press its power button to start it again.', ok: 'Shut down', danger: true, run: power('shutdown') })}>Shut down</button>
      </div>
    </section>
  )
}

function Recovery({ name }: { name: string }) {
  const { data, reload } = useGet<{ made: boolean | null }>('/recovery-key')
  const [key, setKey] = useState('')
  const [again, setAgain] = useState(false)
  const [password, setPassword] = useState('')
  if (!data || data.made === null) return null
  const make = async () => {
    const r = await post<{ key: string }>('/recovery-key', { password })
    setAgain(false)
    setPassword('')
    setKey(r.key)
    reload()
    await refresh()
  }
  const file = 'data:text/plain;charset=utf-8,' + encodeURIComponent(`halOS recovery key for ${name}\n\n${key}\n\nKeep it somewhere safe, away from this machine. Anyone who has it and the drive can read your settings and keys.\n`)
  return (
    <section class="pn c" data-tour="recovery">
      <div class="r">
        <div class="grow"><h2>Recovery key</h2><p class="mut sm lead">Your settings and keys are encrypted, and this machine opens them by itself. The recovery key opens them if the drive moves to another machine.</p></div>
        {data.made
          ? <div class="r"><Chip kind="ok">Created</Chip><button type="button" class="b" onClick={() => setAgain(true)}>Create a new one</button></div>
          : <div class="r"><Chip kind="wa">Not created yet</Chip><Btn kind="p" busy="Creating" run={make}>Create recovery key</Btn></div>}
      </div>
      {again && (
        <Dialog title="Create a new recovery key?" close={() => setAgain(false)}>
          <p class="mut">The one you saved before stops working. Type your password to go on.</p>
          <form onSubmit={e => e.preventDefault()}>
            <Field label="Your password" type="password" value={password} set={setPassword} auto="current-password" focus required />
            <div class="r end"><button type="button" class="b" onClick={() => setAgain(false)}>Cancel</button><Btn kind="p" busy="Creating" run={make}>Create</Btn></div>
          </form>
        </Dialog>
      )}
      {key && (
        <Dialog title="Save your recovery key now" close={() => setKey('')}>
          <p class="mut">This is the only time halOS shows it. Keep it away from this machine, for example in a password manager or on paper.</p>
          <code class="mono box">{key}</code>
          <div class="r end"><Copy text={key} /><a class="b" href={file} download={`${name}-recovery-key.txt`}>Download</a><button type="button" class="b p" onClick={() => setKey('')}>I saved it</button></div>
        </Dialog>
      )}
    </section>
  )
}
