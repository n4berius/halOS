import { post, type System } from '../api'
import { duration } from '../format'
import { ask, set, useGet } from '../store'
import { Chip, Wait } from '../ui'
import { Account } from './account'
import { PowerPanel, UpdatesPanel } from './updates'

export function SystemPage() {
  const { data: s, error, reload } = useGet<System>('/system', '', 60000)
  const power = (action: 'restart' | 'shutdown') => async () => {
    await post('/system/power', { action })
    set({ power: action })
  }
  return (
    <>
      {s ? (
        <div class="g2 even">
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
                ['Name', s.hostname],
                ['Running for', duration(s.uptime_s)],
                ['Addresses', s.addresses.length ? s.addresses.map((a) => <div key={a}><a href={a}>{a}</a></div>) : 'Not on a network'],
              ] as const).map(([k, v]) => <div key={k} class="r"><dt class="mut" style={{ width: '110px' }}>{k}</dt><dd class="fill">{v}</dd></div>)}
            </dl>
          </section>
        </div>
      ) : <Wait error={error} retry={reload} />}
      <UpdatesPanel />
      <PowerPanel />
      <div class="g2">
        <section class="pn c"><h2>Change your password</h2><Account /></section>
        <section class="pn c">
          <h2>Power</h2>
          <p class="mut">Everyone using this machine loses their connection. Models, settings and keys stay as they are.</p>
          <div class="r">
            <button type="button" class="b" onClick={() => ask({ title: 'Restart the machine?', text: 'Chat and connected apps stop for a few minutes while it starts again. Downloads continue afterward.', ok: 'Restart', run: power('restart') })}>Restart</button>
            <button type="button" class="b d" onClick={() => ask({ title: 'Shut down the machine?', text: 'You need to press its power button to start it again.', ok: 'Shut down', danger: true, run: power('shutdown') })}>Shut down</button>
          </div>
        </section>
      </div>
      <section class="pn c"><h2>If you lose access</h2><p class="mut lead">Plug in a screen and keyboard. The menu on the machine can fix the network, set a new halos_admin password and restart it.</p></section>
    </>
  )
}
