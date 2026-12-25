import { useState } from 'preact/hooks'
import { api, post, type EngineNow, type History, type SpeedTest } from '../api'
import { AGAIN, CHARTS, Chart, HistoryTable, RANGES, engineCharts, historyOf, type Range } from '../charts'
import { start } from '../engine'
import { ago, bytes, num } from '../format'
import { ask, theEngine, useGet, useStore } from '../store'
import { Bar, Btn, Chip, Copy, Tabs, Wait } from '../ui'
import { CostPage } from './costs'
import { Tokens } from './usage'

export function Reporting({ sub }: { sub: string[] }) {
  const tab = ['engine', 'system', 'tokens', 'costs', 'speed', 'prometheus'].includes(sub[0]) ? sub[0] : 'engine'
  return (
    <>
      <Tabs base="/reporting" now={tab} label="Reporting sections" items={[['engine', 'Engine'], ['system', 'System'], ['tokens', 'Tokens'], ['costs', 'Costs'], ['speed', 'Speed test'], ['prometheus', 'Prometheus']]} />
      {tab === 'tokens' ? <Tokens /> : tab === 'costs' ? <CostPage /> : tab === 'speed' ? <Speed /> : tab === 'prometheus' ? <Prometheus /> : <Charts which={tab as 'engine' | 'system'} />}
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

const MODE: Record<string, string> = { 'low-power': 'Low power', balanced: 'Balanced', performance: 'Performance' }

function Speed() {
  const { overview } = useStore()
  const { data, error, reload } = useGet<SpeedTest>('/speed', '', 2000)
  const e = theEngine(overview)
  if (!data) return <Wait error={error} retry={reload} />
  const best = (k: 'read_tps' | 'write_tps') => Math.max(...data.results.map((r) => r[k]))
  return (
    <>
      <section class="pn c">
        <div class="r">
          <div class="grow"><h2>Speed test</h2><p class="mut lead">Measures how fast this machine reads a long text and writes a reply with the model that runs now. Change one thing at a time, such as the performance mode, and test again to see what it does.</p></div>
          {!data.step && (e?.state === 'running' ? <Btn kind="p" busy="Starting" run={async () => { await post('/speed'); reload() }}>Start the test</Btn> : e?.state === 'asleep' ? <Btn kind="p" busy="Waking" run={() => start(e)}>Wake the model first</Btn> : <a class="b p" href="#/engines">Start a model first</a>)}
        </div>
        {data.step && <div class="c tight" role="status"><b>{data.step}</b><Bar part={null} label="Speed test" /><p class="mut sm">This takes a minute or two. Chat and apps are slower until it is done.</p></div>}
        {!data.step && data.error && <p class="err" role="alert">{data.error}</p>}
      </section>
      {data.results.length > 0 && (
        <section class="pn c">
          <div class="r"><h2>Results</h2><span class="sp" /><button type="button" class="b" onClick={() => ask({ title: 'Clear all results?', text: 'You can test again at any time.', ok: 'Clear', danger: true, run: async () => { await api('DELETE', '/speed'); reload() } })}>Clear</button></div>
          <p class="mut sm">In tokens per second. A token is about three quarters of a word. The fastest of each is marked.{data.results.some((r) => r.timed) && ' "Timed by halOS" means the engine didn\'t say how fast it was, so halOS measured it from outside.'}</p>
          <div class="tw"><table class="t cards">
            <thead><tr><th scope="col">Model</th><th scope="col">Reads</th><th scope="col">Writes</th><th scope="col">Set up as</th><th scope="col">Tested</th></tr></thead>
            <tbody>{data.results.map((r) => (
              <tr key={r.at}>
                <th scope="row">{r.model}<div class="mut sm" style={{ fontWeight: 400 }}>{r.engine} {r.version}</div>{r.timed && <div class="mut sm" style={{ fontWeight: 400 }}>Timed by halOS</div>}</th>
                {(['read_tps', 'write_tps'] as const).map((k) => <td key={k} data-l={k === 'read_tps' ? 'Reads' : 'Writes'}><b>{num(r[k], r[k] < 10 ? 1 : 0)}</b>{data.results.length > 1 && r[k] === best(k) && <> <Chip kind="ok">Fastest</Chip></>}</td>)}
                <td data-l="Set up as"><span class="sm">{[r.power && (MODE[r.power] ?? r.power) + ' mode', r.npu ? 'GPU and NPU' : 'GPU only', 'IOMMU ' + (r.iommu ? 'on' : 'off')].filter(Boolean).join(', ')}</span></td>
                <td data-l="Tested"><span class="mut sm">{ago(r.at)}</span></td>
              </tr>
            ))}</tbody>
          </table></div>
        </section>
      )}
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
