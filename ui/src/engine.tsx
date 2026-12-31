// Engine actions and the status panel, shared by the dashboard, the engine pages and the chat.
import { del, get, post, type EngineSummary, type FailedStart, type InstalledModel, type UninstallPreview, type UpdateCheck } from './api'
import { bytes, duration, num } from './format'
import { activeJobs, ask, go, isAdmin, refresh, say, useStore } from './store'
import { Bar, Btn, left, part } from './ui'

const unread = (m: { repo: string; refusals_removed: boolean; accepted: unknown } | null) => (m?.refusals_removed && !m.accepted ? m.repo : undefined)

export const start = async (e: EngineSummary) => {
  const run = async () => { await post(`/engines/${e.id}/start`); await refresh() }
  const removed = unread(e.model)
  if (!removed) return run()
  ask({ title: 'Start ' + e.model!.name + '?', text: '', ok: 'Accept and start', removed, run })
}
const goBack = async (e: EngineSummary) => { await post(`/engines/${e.id}/go-back`); await refresh() }
export const restart = (e: EngineSummary) => ask({
  title: 'Restart ' + e.name + '?', text: 'Replies being written now stop. The model takes a few minutes to load again.', ok: 'Restart', removed: unread(e.model),
  run: async () => { await post(`/engines/${e.id}/restart`); await refresh() },
})
export const stop = (e: EngineSummary) => ask({
  title: 'Stop ' + e.name + '?', text: 'Chat and every connected app stop working until you start it again.', ok: 'Stop', danger: true,
  run: async () => { await post(`/engines/${e.id}/stop`); await refresh() },
})
const switchTo = async (m: { id: string; engine: string | null }) => {
  await post(`/engines/${m.engine ?? 'halogen'}/use`, { model: m.id })
  await refresh()
  go('/dashboard')
}
// Picks a model and goes to the dashboard, where the start can be followed. Asks first when it would interrupt someone.
export async function use(m: Pick<InstalledModel, 'id' | 'name' | 'engine' | 'repo' | 'refusals_removed' | 'accepted'>, now: EngineSummary | null) {
  const removed = unread(m)
  if (!now?.model && !removed) return switchTo(m)
  ask({
    title: (now?.model ? 'Switch to ' : 'Start ') + m.name + '?',
    text: !now?.model ? '' : (now.state === 'running' || now.state === 'starting' ? (m.engine && m.engine !== now.id ? now.name + ' stops and another engine takes over' : now.name + ' restarts') + ', so replies being written now stop. ' : '') + 'The model comes back with the settings it had, or gets the recommended ones.'
      // One that somebody stopped on purpose isn’t replaced by another model.
      + (['running', 'starting', 'asleep', 'failed'].includes(now.state) ? ' If it doesn’t start, halOS goes back.' : ''),
    ok: now?.model ? 'Switch' : 'Start', removed, run: () => switchTo(m),
  })
}

/** How long a start takes, as far as halOS knows. */
export const wakeTime = (e: EngineSummary) => e.load_seconds ? 'about ' + (e.load_seconds < 90 ? e.load_seconds + ' seconds' : duration(e.load_seconds)) : 'a few minutes'

export const StartStop = ({ e, primary }: { e: EngineSummary; primary?: boolean }) =>
  e.state === 'not_set_up' ? <a class={primary ? 'b p' : 'b'} href={'#/models/get/' + e.id}>Choose a model</a>
    : e.state === 'stopped' || e.state === 'failed' ? <Btn kind={primary ? 'p' : ''} busy="Starting" run={() => start(e)}>{e.state === 'failed' ? 'Try again' : 'Start'}</Btn>
      : e.state === 'asleep' ? <><Btn busy="Waking" run={() => start(e)}>Wake up</Btn><Btn run={() => stop(e)}>Stop</Btn></>
      : <Btn run={() => stop(e)}>{e.state === 'running' ? 'Stop' : 'Cancel start'}</Btn>

// ---- Installing and uninstalling ----
export const install = async (id: string) => { await post(`/engines/${id}/install`); await refresh() }

/** Says what would happen, then takes it off the drive. `done` reloads what only the page holds. */
export async function uninstall(id: string, name: string, done?: () => void) {
  const p = await get<UninstallPreview>(`/engines/${id}/uninstall`)
  if (p.blocked) return say(p.blocked, true)
  const tools = id === 'bench'
  ask({
    title: tools ? 'Uninstall the benchmark tools?' : `Uninstall ${name}?`,
    text: [
      p.disk ? `This frees up to ${bytes(p.disk)} on the system drive${p.versions > 1 ? `, with the ${p.versions} versions on it` : ''}.` : '',
      tools ? 'The next benchmark downloads them again.' : 'Its models and settings stay, and you can install it again here.',
      p.models.length ? `No other installed engine runs ${p.models.join(', ')}. ${p.models.length > 1 ? 'They stay' : 'It stays'} on the drive, unused.` : '',
    ].filter(Boolean).join(' '),
    ok: 'Uninstall', danger: true,
    run: async () => {
      const { freed } = await post<{ freed: number }>(`/engines/${id}/uninstall`)
      say(freed > 1e8 ? `Uninstalled. That freed ${bytes(freed)}.` : 'Uninstalled.')
      await refresh()
      done?.()
    },
  })
}

/** An install on its way, with a way to call it off, or why it failed. */
export function Installing({ id, name, installing, error }: { id: string; name: string; installing: boolean; error: string }) {
  const { overview } = useStore()
  if (installing) {
    const j = activeJobs(overview).find((x) => x.kind === 'image' && x.engine === id)
    return (
      <div class="c tight" role="status">
        <b>Getting {name}</b>
        <Bar part={j ? part(j) : null} label={name + ' download'} />
        <p class="mut sm">{j?.total ? `${bytes(j.done)} of ${bytes(j.total)}. ${left(j)}` : 'This can take a few minutes.'}</p>
        {isAdmin() && <Btn label={'Cancel installing ' + name} run={async () => { await del(`/engines/${id}/install`); await refresh() }}>Cancel</Btn>}
      </div>
    )
  }
  return error ? <div class="note er" role="alert"><b>{name} didn’t install.</b> {error}</div> : null
}

/** On the page of an add-on whose program an admin uninstalled: nothing is made until it is back. */
export function Gone({ id }: { id: 'audio' | 'images' }) {
  const { overview } = useStore()
  const e = id === 'audio' ? overview?.sound_engine : overview?.picture_engine
  if (e?.installing) return <Installing id={id} name={e.name} installing error="" />
  if (!e?.uninstalled) return null
  return <>
    <div class="note wa" role="note">
      <b>{e.name}, the program that does this, was uninstalled.</b>
      {isAdmin() ? <div class="r"><Btn busy="Installing" run={() => install(id)}>Install it again</Btn></div> : ' An admin can install it again.'}
    </div>
    <Installing id={id} name={e.name} installing={false} error={isAdmin() ? e.install_error : ''} />
  </>
}

// What is happening while an engine installs or starts, or why it did not.
export function Progress({ e }: { e: EngineSummary }) {
  const { overview } = useStore()
  if (e.state === 'installing') {
    const j = activeJobs(overview).find((x) => x.kind === 'image' && x.engine === e.id)
    return (
      <div class="c tight" role="status">
        <b>Step 1 of 2: getting the {e.name} engine</b>
        <Bar part={j ? part(j) : null} label="Engine download" />
        <p class="mut sm">{j?.total ? `${bytes(j.done)} of ${bytes(j.total)}. ${left(j)}` : e.message || 'This only happens the first time and after an update.'}</p>
      </div>
    )
  }
  if (e.installing || e.install_error) return <Installing id={e.id} name={e.name} installing={e.installing} error={e.install_error} />
  if (e.state === 'starting') {
    return (
      <div class="c tight" role="status">
        <b>Loading the model into memory</b>
        <Bar part={null} label="Loading the model" />
        <p class="mut sm">{e.message || 'This can take a few minutes for a large model.'} You can leave this page.</p>
      </div>
    )
  }
  if (e.state === 'failed') {
    return (
      <div class="note er" role="alert">
        <b>{e.name} did not start.</b> {e.message}
        {e.go_back && <>
          <p class="sm" style={{ overflowWrap: 'anywhere' }}>{e.go_back.model} on {e.go_back.engine} ran last.</p>
          <p><Btn busy="Starting" run={() => goBack(e)}>Go back to it</Btn></p>
        </>}
      </div>
    )
  }
  return null
}

/** What halOS did after a start that didn't work, on the dashboard and the engine's page, until an
 *  admin has seen it. `engine` leaves out what is about another one. */
/** How the model does after an update, next to how it did before. */
export function CheckedUpdate() {
  const { overview } = useStore()
  const c = overview?.update_check
  if (!c) return null
  const answer = async (back: boolean) => { await post('/update-check', { back }); await refresh() }
  const keep = (label: string) => <Btn busy="Saving" run={() => answer(false)}>{label}</Btn>
  if (c.state === 'waiting' || c.state === 'checking') return (
    <div class="note c" role="status">
      <p><b>Checking the update ({c.update}).</b> {c.state === 'waiting' ? 'A short test starts when nobody is using the model.' : 'A short test, about a minute. You can keep using the model.'}</p>
      <div class="r">{keep('Skip the check')}</div>
    </div>
  )
  if (c.state !== 'worse') return (
    <div class="note c" role="status">
      <p><b>{c.state === 'same' ? `The update was checked: ${c.model} does as well as before.` : `The update (${c.update}) couldn’t be checked.`}</b> {c.why}</p>
      {c.rows.length > 0 && <Compared rows={c.rows} />}
      <div class="r">{keep('OK')}</div>
    </div>
  )
  return (
    <div class="note wa c" role="status">
      <p><b>{c.model} does worse since the update ({c.update}).</b></p>
      <Compared rows={c.rows} />
      {!c.back_to && <p class="sm">The version before is no longer on this machine.</p>}
      <div class="r">
        {c.back_to && <Btn kind="p" busy="Going back" run={() => answer(true)}>Go back to {c.back_to}</Btn>}
        {keep('Keep the update')}
      </div>
    </div>
  )
}
function Compared({ rows }: { rows: UpdateCheck['rows'] }) {
  const value = (r: UpdateCheck['rows'][number], n: number) => num(n, n < 10 && r.of === null ? 1 : 0) + (r.of === null ? '' : ' of ' + r.of) + (r.unit ? ' ' + r.unit : '')
  return (
    <div class="tw"><table class="t cards">
      <thead><tr><th scope="col">What</th><th scope="col">Before</th><th scope="col">Now</th></tr></thead>
      <tbody>{rows.map((r) => <tr key={r.label}><th scope="row">{r.label}</th><td data-l="Before">{value(r, r.before)}</td><td data-l="Now">{r.worse ? <b>{value(r, r.now)} (worse)</b> : value(r, r.now)}</td></tr>)}</tbody>
    </table></div>
  )
}

export function WentBack({ engine }: { engine?: string }) {
  const { overview } = useStore()
  const f = overview?.failed_start
  if (!f || (engine && engine !== f.engine && engine !== f.running?.engine)) return null
  return <Note f={f} />
}
function Note({ f }: { f: FailedStart }) {
  const again = () => ask({
    title: 'Try ' + f.model_name + ' again?',
    text: (f.changes.length ? 'It is started with the settings that didn’t work. ' : '') + 'The model that runs now stops. If it doesn’t start, halOS goes back again.',
    ok: 'Try again',
    run: async () => { await post('/failed-start/retry'); await refresh() },
  })
  return (
    <div class="note wa c" role="status" style={{ overflowWrap: 'anywhere' }}>
      <p><b>{f.model_name} didn’t start.</b> {f.outcome === 'same_model'
        ? 'halOS started it the way it last worked' + (f.went_back_to ? ', on ' + f.engine_name + ' ' + f.went_back_to : '') + '.'
        : f.outcome === 'model_before' ? 'halOS went back to ' + f.running!.model_name + (f.running!.engine !== f.engine ? ' on ' + f.running!.engine_name : '') + '.'
          : 'Nothing else could be started either.'}</p>
      {f.changes.length > 0 && <div><p class="sm">What differs from the settings it last worked with:</p>
        <ul class="sm changes">{f.changes.map((c) => <li key={c.label}><b>{c.label}:</b> {c.tried} when it didn’t start, {c.worked} when it last worked</li>)}</ul></div>}
      <details class="sm"><summary>What the engine said</summary><p class="mono">{f.why}</p></details>
      {f.went_back_to && <p class="sm">To try the newer version again, <a href={'#/engines/' + f.engine + '/version'}>install it under Version</a>.</p>}
      <div class="r">
        {!f.went_back_to && <button type="button" class="b" onClick={again}>Try again</button>}
        <Btn run={async () => { await post('/failed-start/dismiss'); await refresh() }}>Dismiss</Btn>
      </div>
    </div>
  )
}
