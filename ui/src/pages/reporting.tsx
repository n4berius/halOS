import { useState } from 'preact/hooks'
import type { Metrics } from '../api'
import { CHARTS, LineChart, MetricsTable, RANGES, type Range } from '../charts'
import { useGet } from '../store'
import { Copy, Tabs, Wait } from '../ui'

export function Reporting({ sub }: { sub: string[] }) {
  const tab = ['engine', 'system', 'prometheus'].includes(sub[0]) ? sub[0] : 'engine'
  return (
    <>
      <Tabs base="/reporting" now={tab} label="Reporting sections" items={[['engine', 'Engine'], ['system', 'System'], ['prometheus', 'Prometheus']]} />
      {tab === 'prometheus' ? <Prometheus /> : <Charts which={tab as 'engine' | 'system'} />}
    </>
  )
}

function Charts({ which }: { which: 'engine' | 'system' }) {
  const [range, setRange] = useState<Range>('1h')
  const [table, setTable] = useState(false)
  const [shown, setShown] = useState<{ range: Range; points: Metrics[] } | null>(null)
  const { data, error, loading, reload } = useGet<{ points: Metrics[] }>('/metrics?range=' + range, '', range === '1h' ? 10000 : 60000)
  const [asked, setAsked] = useState<typeof data>(null)
  // Keep the old charts, faded, until the answer for the new range is here.
  if (data && data !== asked) { setAsked(data); setShown({ range, points: data.points }) }
  const stale = shown?.range !== range
  return (
    <>
      <div class="r" role="group" aria-label="Time range">
        {RANGES.map(([id, name]) => <button key={id} type="button" class={'b' + (range === id ? ' p' : '')} aria-pressed={range === id} onClick={() => setRange(id)}>{name}</button>)}
        <span class="sp" />
        <button type="button" class="b" onClick={() => setTable(!table)}>{table ? 'Show charts' : 'Show as a table'}</button>
      </div>
      {error && <p class="err" role="alert">{error}</p>}
      {!shown ? <Wait error={error} retry={reload} /> : table ? <MetricsTable defs={CHARTS[which]} points={shown.points} range={shown.range} />
        : <div class="g2">{CHARTS[which].map((d) => <LineChart key={d.title} def={d} points={shown.points} range={shown.range} loading={stale && loading} />)}</div>}
    </>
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
      <pre>{text}</pre>
      <Copy text={text} />
    </section>
  )
}
