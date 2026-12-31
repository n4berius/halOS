// "Tune for me" on an engine's page: halOS tries a few speed settings and keeps the fastest.
import { api, post, type Tuning, type TuneRow } from '../api'
import { say, explain, useGet } from '../store'
import { Btn, Chip } from '../ui'

const secs = (s: number | null) => s === null ? '…' : s.toFixed(1) + ' s'
const WORD = { start: 'Start', testing: 'Testing', kept: 'Kept', no_gain: 'No gain', slower: 'Slower', failed: 'Didn’t start' }

function Rows({ rows, running }: { rows: TuneRow[]; running: boolean }) {
  return (
    <div class="tries">
      {rows.map((r, i) => (
        <div key={i}>
          <span>{r.label}</span><b>{r.outcome === 'failed' ? '' : secs(r.seconds)}</b>
          {r.outcome === 'kept' ? <Chip kind="ok">{running ? 'Faster' : 'Kept'}</Chip> : <span class="mut sm">{WORD[r.outcome]}</span>}
        </div>
      ))}
    </div>
  )
}

const TIMES = 'Times are for a typical question: reading about 6 pages and writing 1.'

export function Tune({ engine, watch, changed }: { engine: string; watch: string; changed: () => void }) {
  const { data, reload } = useGet<Tuning>('/tune', watch, 2000)
  if (!data) return null
  const { can, running, found, error } = data
  const act = (run: () => Promise<unknown>) => () => run().then(() => { reload(); changed() }, (e) => say(explain(e), true))
  if (running?.engine === engine) {
    const left = Math.ceil(running.seconds_left / 60)
    return (
      <section class="pn c">
        <div class="r"><h2 class="grow">Tuning: try {running.at} of {running.of}</h2>{left > 0 && <span class="mut sm">About {left === 1 ? 'a minute' : left + ' minutes'} left</span>}</div>
        <div class="bar" role="progressbar" aria-label="Tuning" aria-valuemin={0} aria-valuemax={running.of} aria-valuenow={running.at - 1}><div style={{ width: Math.round((100 * (running.at - 0.5)) / running.of) + '%' }} /></div>
        <p class="mut sm">{running.step}. The model can’t answer until this is done.</p>
        {running.rows.length > 0 && <><Rows rows={running.rows} running /><p class="mut sm">{TIMES}</p></>}
        <div class="r"><span class="sp" /><Btn run={act(() => post('/tune/stop'))}>Stop and keep my settings</Btn></div>
      </section>
    )
  }
  if (found?.engine === engine) {
    const { before_s: was, after_s: is, changed: kept, in_use, stopped } = found
    const gain = kept && was && is ? Math.round((100 * (was - is)) / was) : 0
    return (
      <section class="pn c">
        <div class="r"><h2 class="grow">{kept ? gain + '% less waiting' : stopped ? 'Tuning stopped' : 'Your settings are already the fastest'}</h2>{kept && in_use && <Chip kind="ok">In use</Chip>}</div>
        {kept && <p>A typical question takes <b>{secs(is)}</b> instead of {secs(was)}.</p>}
        {stopped && <p>{stopped}</p>}
        {found.rows.length > 0 && <><Rows rows={found.rows} running={false} /><p class="mut sm">{TIMES}</p></>}
        {kept && <p class="mut sm">Your old settings are saved under Setups as “Before tuning”.</p>}
        <div class="r">
          {kept && in_use && <Btn run={act(() => post('/tune/undo'))}>Go back to my settings</Btn>}
          <span class="sp" />
          <Btn kind="p" run={act(() => api('DELETE', '/tune'))}>Done</Btn>
        </div>
      </section>
    )
  }
  if (can?.engine !== engine) return error ? <section class="pn c"><h2>Tuning didn’t finish</h2><p>{error}</p><div class="r"><span class="sp" /><Btn run={act(() => api('DELETE', '/tune'))}>Close</Btn></div></section> : null
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow" style={{ flexBasis: '260px' }}>
          <h2>Tune for me</h2>
          <p class="mut" style={{ marginTop: '4px' }}>halOS tries a few speed settings on this machine and keeps the fastest that fits. The model can’t answer for about {can.minutes} {can.minutes === 1 ? 'minute' : 'minutes'}. Conversation length and the quality of answers stay the same.</p>
          {error && <p style={{ marginTop: '4px' }}>Last time it didn’t finish: {error}</p>}
        </div>
        <Btn kind="p" busy="Starting" run={act(() => post('/tune'))}>Tune for me</Btn>
      </div>
    </section>
  )
}
