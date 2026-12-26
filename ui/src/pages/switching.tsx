// Switch models on request: an app names a model, and halOS loads it. Off until an admin turns it on.
import { put, type Switching } from '../api'
import { explain, say, useGet } from '../store'
import { Chip, Toggle } from '../ui'

const KEEP = [0, 1, 5, 15, 30, 60]
const WHY = { accept: 'Accept its warning or terms under Models first.', engine: 'Start it once, to install its engine.', too_big: 'Too big for this machine with its recommended settings.' }

export function SwitchModels() {
  const { data, reload } = useGet<Switching>('/switching', '', 3000)
  if (!data) return null
  const save = (change: Partial<Switching>, off: Record<string, boolean> = {}) => {
    const { on, admins_only, keep } = { ...data, ...change }
    return put('/switching', { on, admins_only, keep, off }).then(() => { say('Saved'); reload() }, (e) => { say(explain(e), true); reload() })
  }
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h3>Switch models on request</h3>{data.loading && <Chip kind="in2">Loading {data.loading}</Chip>}</div>
          <p class="mut" style={{ marginTop: '4px' }}>When an app names another model on this machine, halOS loads it. The request waits, which can take minutes for a large model.</p>
        </div>
        <Toggle label="Switch models on request" on={data.on} set={(on) => save({ on })} />
      </div>
      {data.on && <>
        <div class="r">
          <label class="f grow"><span>Who can load another model</span>
            <select class="in" value={data.admins_only ? 'admins' : 'all'} onChange={(e) => save({ admins_only: e.currentTarget.value === 'admins' })}>
              <option value="all">Everybody</option>
              <option value="admins">Admins only</option>
            </select>
          </label>
          <label class="f grow"><span>While others use a model, it stays</span>
            <select class="in" value={data.keep} onChange={(e) => save({ keep: Number(e.currentTarget.value) })}>
              {[...new Set([...KEEP, data.keep])].sort((a, b) => a - b).map((m) => <option key={m} value={m}>{m ? 'at most ' + m + (m === 1 ? ' minute' : ' minutes') : 'only until its answers are done'}</option>)}
            </select>
          </label>
        </div>
        <p class="mut sm">Answers that are being written are always finished first.{data.waiting > 0 && ` Requests waiting now: ${data.waiting}.`}</p>
        <div class="rows">
          {data.models.map((m) => (
            <label key={m.engine + m.key} class="radio">
              <input type="checkbox" checked={m.allowed} onChange={(e) => save({}, { [m.key]: !e.currentTarget.checked })} />
              <span class="fill"><b>{m.name}</b> <span class="mut sm">on {m.engine}. Apps call it <span class="mono">{m.call}</span></span>{m.allowed && m.why_not && <span class="err sm"> {WHY[m.why_not]}</span>}</span>
            </label>
          ))}
          {!data.models.length && <p class="mut">No chat model is on this machine yet.</p>}
        </div>
      </>}
    </section>
  )
}
