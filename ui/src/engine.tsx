// Engine actions and the status panel, shared by the dashboard, the engine pages and the chat.
import { post, type EngineSummary, type FailedStart, type InstalledModel } from './api'
import { bytes, duration } from './format'
import { activeJobs, ask, go, refresh, useStore } from './store'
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
  e.state === 'not_set_up' ? <a class="b p" href={'#/models/get/' + e.id}>Choose a model</a>
    : e.state === 'stopped' || e.state === 'failed' ? <Btn kind={primary ? 'p' : ''} busy="Starting" run={() => start(e)}>{e.state === 'failed' ? 'Try again' : 'Start'}</Btn>
      : e.state === 'asleep' ? <><Btn busy="Waking" run={() => start(e)}>Wake up</Btn><Btn run={() => stop(e)}>Stop</Btn></>
      : <Btn run={() => stop(e)}>{e.state === 'running' ? 'Stop' : 'Cancel start'}</Btn>

// What is happening while an engine starts, or why it did not.
export function Progress({ e }: { e: EngineSummary }) {
  const { overview } = useStore()
  if (e.state === 'installing') {
    const j = activeJobs(overview).find((x) => x.kind === 'image')
    return (
      <div class="c tight" role="status">
        <b>Step 1 of 2: getting the {e.name} engine</b>
        <Bar part={j ? part(j) : null} label="Engine download" />
        <p class="mut sm">{j?.total ? `${bytes(j.done)} of ${bytes(j.total)}. ${left(j)}` : e.message || 'This only happens the first time and after an update.'}</p>
      </div>
    )
  }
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
