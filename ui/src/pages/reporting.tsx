import { useState } from 'preact/hooks'
import { type EngineNow, type History } from '../api'
import { AGAIN, CHARTS, Chart, HistoryTable, RANGES, engineCharts, historyOf, type Range } from '../charts'
import { bytes, num } from '../format'
import { useGet, useStore } from '../store'
import { CodeBox, Tabs, Wait } from '../ui'
import { CostPage } from './costs'
import { Created } from './created'
import { Tokens } from './usage'

export function Reporting({ sub }: { sub: string[] }) {
  const tab = ['engine', 'system', 'tokens', 'created', 'costs', 'prometheus'].includes(sub[0]) ? sub[0] : 'engine'
  return (
    <>
      <Tabs base="/reporting" now={tab} label="Reporting sections" items={[['engine', 'Engine'], ['system', 'System'], ['tokens', 'Tokens'], ['created', 'Created'], ['costs', 'Costs'], ['prometheus', 'Prometheus']]} />
      {tab === 'created' ? <Created /> : tab === 'tokens' ? <Tokens /> : tab === 'costs' ? <CostPage /> : tab === 'prometheus' ? <Prometheus /> : <Charts which={tab as 'engine' | 'system'} />}
    </>
  )
}

function Charts({ which }: { which: 'engine' | 'system' }) {
  const [range, setRange] = useState<Range>('1h')
  const [table, setTable] = useState(false)
  const [shown, setShown] = useState<{ range: Range; data: History } | null>(null)
  const { data, error, loading, reload } = useGet<History>(historyOf(range), '', AGAIN[range])
  const [asked, setAsked] = useState<typeof data>(null)
  // Keep the old charts, faded, until the answer for the new range is here.
  if (data && data !== asked) { setAsked(data); setShown({ range, data }) }
  const stale = shown?.range !== range
  const now = useStore().overview?.engine_now
  const defs = !shown ? [] : which === 'engine' ? engineCharts(now, shown.data) : CHARTS.system
  return (
    <>
      <div class="r ranges">
        <div class="seg" role="group" aria-label="Time range">
          {RANGES.map(([id, name, long]) => <button key={id} type="button" aria-pressed={range === id} aria-label={long} title={long} onClick={() => setRange(id)}>{name}</button>)}
        </div>
        <span class="sp" />
        <button type="button" class="b" onClick={() => setTable(!table)}>{table ? 'Show charts' : 'Show as a table'}</button>
      </div>
      {error && <p class="err" role="alert">{error}</p>}
      {!shown ? <Wait error={error} retry={reload} /> : table ? <HistoryTable defs={defs} data={shown.data} />
        : <div class="g2">{defs.map((d) => <Chart key={d.title} def={d} data={shown.data} fade={stale && loading} />)}</div>}
      {which === 'engine' && now?.saved && <Saved now={now} />}
    </>
  )
}

function Saved({ now }: { now: EngineNow }) {
  const s = now.saved!
  return (
    <section class="pn c">
      <h2>Saved conversations, right now</h2>
      <p class="mut lead">The engine keeps earlier conversations ready, so that the next message starts sooner. This is also called the prompt cache.</p>
      <dl class="tally">
        <div><dt>Kept</dt><dd>{num(s.entries)}{s.bytes !== null && ' in ' + bytes(s.bytes)}</dd></div>
        {s.dropped !== null && <div><dt>Removed to make room since the start</dt><dd>{num(s.dropped)}</dd></div>}
        {s.disk_bytes !== null && <div><dt>Also on the drive</dt><dd>{bytes(s.disk_bytes)}{s.disk_budget !== null && ' of ' + bytes(s.disk_budget)}</dd></div>}
        {now.waiting_for_memory !== null && <div><dt>Requests waiting for conversation memory</dt><dd>{num(now.waiting_for_memory)}</dd></div>}
      </dl>
    </section>
  )
}

function Prometheus() {
  const text = `scrape_configs:
  - job_name: halos
    scheme: ${location.protocol.replace(':', '')}
    metrics_path: /metrics
    authorization:
      credentials: YOUR_SERVICE_TOKEN
    static_configs:
      - targets: ["${location.host}"]`
  return (
    <section class="pn c">
      <h2>Use your own Prometheus</h2>
      <p class="mut lead">halOS already draws these charts for you. If you also run Prometheus, it can read the same numbers from this machine.</p>
      <p class="lead"><b>1.</b> Create a service token that can use metrics only.</p>
      <a class="b" href="#/credentials/tokens">Create a service token</a>
      <p class="lead"><b>2.</b> Add this to your Prometheus settings file, with your token in place of YOUR_SERVICE_TOKEN.</p>
      <CodeBox name="prometheus.yml" text={text} />
    </section>
  )
}
