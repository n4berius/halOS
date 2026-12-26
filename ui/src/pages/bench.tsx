import { useState } from 'preact/hooks'
import { api, post, type Benchmarks, type BenchRun, type SpeedTest } from '../api'
import { start } from '../engine'
import { ago, num } from '../format'
import { margin, took } from '../score'
import { ask, theEngine, useGet, useStore } from '../store'
import { Bar, Btn, Chip, Tabs, Wait } from '../ui'

export function Bench({ sub }: { sub: string[] }) {
  const tab = sub[0] === 'speed' ? 'speed' : 'quality'
  return (
    <>
      <Tabs base="/benchmarks" now={tab} label="Benchmark sections" items={[['quality', 'Quality'], ['speed', 'Speed']]} />
      {tab === 'speed' ? <Speed /> : <Quality />}
    </>
  )
}

function Quality() {
  const { overview } = useStore()
  const { data, error, reload } = useGet<Benchmarks>('/bench', '', 3000)
  const [off, setOff] = useState<string[]>([])
  const [full, setFull] = useState(false)
  const e = theEngine(overview)
  if (!data) return <Wait error={error} retry={reload} />
  const chosen = data.tests.filter((t) => !off.includes(t.id))
  const seconds = chosen.reduce((n, t) => n + (full ? t.full_s : t.quick_s), 0)
  const going = data.runs.find((r) => r.state === 'running')
  const act = async (r: BenchRun, what: string) => { await post(`/bench/${r.id}/${what}`); reload() }
  return (
    <>
      <section class="pn c">
        <h2>Test a model</h2>
        <p class="mut lead">Well-known tests of how good the answers are, run on this machine with the model and settings you have now.</p>
        {!data.ready && <p class="note">This version of halOS doesn't have the questions yet. An update will bring them.</p>}
        <div class="r ranges">
          <b class="grow">{e?.model?.name ?? 'No model is chosen'}</b>
          <div class="seg" role="group" aria-label="Size">
            {([[false, 'Quick sample'], [true, 'Full run']] as const).map(([v, name]) => <button key={name} type="button" aria-pressed={full === v} onClick={() => setFull(v)}>{name}</button>)}
          </div>
        </div>
        <div class="tw"><table class="t cards">
          <thead><tr><th scope="col">Run</th><th scope="col">Area</th><th scope="col">Benchmark</th><th scope="col">Questions</th><th scope="col">Margin</th><th scope="col">Takes about</th></tr></thead>
          <tbody>{data.tests.map((t) => {
            const count = full ? t.total : t.quick
            return (
              <tr key={t.id}>
                <td data-l="Run"><input type="checkbox" checked={!off.includes(t.id)} aria-label={t.name} onChange={() => setOff(off.includes(t.id) ? off.filter((x) => x !== t.id) : [...off, t.id])} /></td>
                <th scope="row">{t.area}</th>
                <td data-l="Benchmark">{t.name}</td>
                <td data-l="Questions">{count === t.total ? `All ${num(count)}` : `${num(count)} of ${num(t.total)}`}</td>
                <td data-l="Margin">±{margin(count / 2, count)}</td>
                <td data-l="Takes about">{took(full ? t.full_s : t.quick_s)}</td>
              </tr>
            )
          })}</tbody>
        </table></div>
        <div class="r">
          <div class="grow">
            <b>About {took(seconds)}</b>
            <div class="mut sm">{data.measured ? 'From the last speed test of this machine. ' : 'A rough guess. Run a speed test for a better one. '}Others can keep using the model, and their requests go first. You can pause or stop, and finished answers are kept. Does not count toward anyone's token limits. The first run downloads the questions and a few GB of tools.</div>
          </div>
          {e?.state === 'running' ? <Btn kind="p" busy="Starting" disabled={!data.ready || !!data.step || !chosen.length} run={async () => { await post('/bench', { tests: chosen.map((t) => t.id), full }); reload() }}>Start the tests</Btn> : e?.state === 'asleep' ? <Btn kind="p" busy="Waking" run={() => start(e)}>Wake the model first</Btn> : <a class="b p" href="#/engines">Start a model first</a>}
        </div>
      </section>
      {going && (
        <section class="pn c">
          <div class="r"><div class="grow"><h2>Running: {going.model}</h2><p class="mut" role="status">{data.step}</p></div><Btn busy="Pausing" run={() => act(going, 'pause')}>Pause</Btn><Btn busy="Stopping" run={() => act(going, 'stop')}>Stop</Btn></div>
          <Bar part={going.parts.reduce((n, p) => n + p.done, 0) / going.parts.reduce((n, p) => n + p.count, 0)} label="Benchmark" />
        </section>
      )}
      {data.runs.length > 0 && <Results data={data} act={act} reload={reload} />}
    </>
  )
}

const STATE = { running: 'Running', paused: 'Paused', stopped: 'Stopped', done: 'Done' }

function Results({ data, act, reload }: { data: Benchmarks; act: (r: BenchRun, what: string) => Promise<void>; reload: () => void }) {
  const score = (r: BenchRun, id: string) => r.parts.find((p) => p.test === id)
  return (
    <section class="pn c">
      <h2>Compare</h2>
      <p class="mut lead">Percent right, newest first. When two scores are closer than their margins, these tests can't tell the models apart.</p>
      <div class="tw"><table class="t cards">
        <thead><tr><th scope="col">Area</th>{data.runs.map((r) => (
          <th key={r.id} scope="col">{r.model}<div class="mut sm">{r.engine} {r.version}, {r.full ? 'full' : 'quick'}, {ago(r.at)}</div></th>
        ))}</tr></thead>
        <tbody>
          {data.tests.filter((t) => data.runs.some((r) => score(r, t.id))).map((t) => (
            <tr key={t.id}>
              <th scope="row">{t.area}<div class="mut sm" style={{ fontWeight: 400 }}>{t.name}</div></th>
              {data.runs.map((r) => {
                const p = score(r, t.id)
                return <td key={r.id} data-l={r.model}>{p?.done ? <><b>{num((100 * p.right) / p.done)} ±{margin(p.right, p.done)}</b>{p.done < p.count && <div class="mut sm">after {num(p.done)} of {num(p.count)}</div>}</> : <span class="mut">{p ? 'Not yet' : 'Not tested'}</span>}</td>
              })}
            </tr>
          ))}
          <tr>
            <th scope="row">This run</th>
            {data.runs.map((r) => (
              <td key={r.id} data-l={r.model}>
                <Chip kind={r.state === 'done' ? 'ok' : undefined}>{STATE[r.state]}</Chip>
                {r.note && <div class="err sm">{r.note}</div>}
                <div class="r">
                  {(r.state === 'paused' || r.state === 'stopped') && <Btn busy="Starting" disabled={!!data.step} run={() => act(r, 'resume')}>Go on</Btn>}
                  {r.state !== 'running' && <button type="button" class="b" onClick={() => ask({ title: 'Remove this run?', text: `Its results for ${r.model} are deleted.`, ok: 'Remove', danger: true, run: async () => { await api('DELETE', '/bench/' + r.id); reload() } })}>Remove</button>}
                </div>
              </td>
            ))}
          </tr>
        </tbody>
      </table></div>
      <p class="mut sm">For comparing models on your own machines. These are not the published scores: the sample, settings and engine differ.</p>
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
        {data.step && <div class="c tight" role="status"><b>{data.step}</b><Bar part={null} label="Speed test" /><p class="mut sm">This takes a few minutes. Chat and apps are slower until it is done.</p></div>}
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
      {[['lengths', 'Texts of other lengths', 'Tokens a second while reading a text of this many tokens.', 'tokens'], ['together', 'Several at once', 'Tokens a second written for all requests together.', 'requests']].map(([k, title, about, unit]) => {
        const key = k as 'lengths' | 'together'
        const sizes = [...new Set(data.results.flatMap((r) => (r[key] ?? []).map(([n]) => n)))].sort((a, b) => a - b)
        const rows = data.results.filter((r) => r[key]?.length)
        if (!rows.length) return null
        // Reading lengths differ a little from test to test, so they are matched roughly.
        const near = (n: number, m: number) => Math.abs(n - m) <= m / 20
        const shown = sizes.filter((n, i) => !i || !near(n, sizes[i - 1]))
        return (
          <section class="pn c" key={k}>
            <h2>{title}</h2>
            <p class="mut sm">{about}</p>
            <div class="tw"><table class="t cards">
              <thead><tr><th scope="col">Model</th>{shown.map((n) => <th key={n} scope="col">{num(n)} {unit}</th>)}</tr></thead>
              <tbody>{rows.map((r) => (
                <tr key={r.at}>
                  <th scope="row">{r.model}<div class="mut sm" style={{ fontWeight: 400 }}>{r.engine}, {ago(r.at)}</div></th>
                  {shown.map((n) => { const hit = r[key]!.find(([m]) => near(m, n)); return <td key={n} data-l={`${num(n)} ${unit}`}>{hit ? num(hit[1]) : <span class="mut">-</span>}</td> })}
                </tr>
              ))}</tbody>
            </table></div>
          </section>
        )
      })}
    </>
  )
}
