// Tokens read and written since halOS began to count: three numbers for the dashboard, and who used them.
import { useEffect, useRef, useState } from 'preact/hooks'
import type { Costs, Usage, UsageRow } from '../api'
import { ago, date, num, plain } from '../format'
import { Cost } from '../money'
import { useGet } from '../store'
import { Chip, Spark, Wait } from '../ui'

/** Counts up to a new number, unless the person asked for less movement. */
function Rolling({ n }: { n: number }) {
  const [shown, setShown] = useState(n)
  const now = useRef(n)
  useEffect(() => {
    const from = now.current, start = performance.now()
    if (from === n || matchMedia('(prefers-reduced-motion: reduce)').matches) { now.current = n; setShown(n); return }
    let frame = 0
    const step = (t: number) => {
      const part = Math.min(1, (t - start) / 900)
      now.current = Math.round(from + (n - from) * (1 - (1 - part) ** 3))
      setShown(now.current)
      if (part < 1) frame = requestAnimationFrame(step)
    }
    frame = requestAnimationFrame(step)
    return () => cancelAnimationFrame(frame)
  }, [n])
  return <>{num(shown)}</>
}

const Numbers = ({ t, days = [] }: { t: Usage['total']; days?: { input: number; output: number }[] }) => (
  <dl class="tally">
    <div><dt>Total tokens</dt><dd class="big"><Rolling n={t.input + t.output} /><Cost micro={t.input_cost + t.output_cost} /><Spark values={days.map((d) => d.input + d.output)} /></dd></div>
    <div><dt>Input</dt><dd><Rolling n={t.input} /><Cost micro={t.input_cost} /><Spark values={days.map((d) => d.input)} /></dd></div>
    <div><dt>Output</dt><dd><Rolling n={t.output} /><Cost micro={t.output_cost} /><Spark values={days.map((d) => d.output)} /></dd></div>
  </dl>
)

/** Four tokens are about three words, and a novel has about 90,000 of them. */
function inBooks(output: number): string {
  const words = output * 0.75, novels = words / 90000
  if (!output) return 'Send a first message, and the counting starts.'
  if (novels >= 1) return 'The answers would fill about ' + plain(Math.round(novels), 'novel') + '.'
  return 'The answers come to about ' + plain(Math.max(1, Math.round(words / 300)), 'book page') + '.'
}

/** Tokens of each of the last days, up to 30, from the first one something was counted on. */
function daily(costs: Costs | null | undefined) {
  if (!costs?.days.length) return []
  const sums = new Map(costs.days.map((d) => [d.day, Object.values(d.models).reduce((a, m) => ({ input: a.input + m.input, output: a.output + m.output }), { input: 0, output: 0 })]))
  const today = Math.floor(Date.now() / 86400000)
  const first = Math.max(today - 29, Math.min(...sums.keys()))
  return Array.from({ length: Math.max(0, today - first + 1) }, (_, i) => sums.get(first + i) ?? { input: 0, output: 0 })
}

export function Tally() {
  const days = daily(useGet<Costs>('/costs?range=all', '', 30000).data)
  const { data, error, reload } = useGet<Usage>('/usage?range=all', '', 10000)
  return (
    <section class="pn c">
      <div class="r"><h2>Tokens</h2><span class="sp" /><a href="#/reporting/tokens">See who used them</a></div>
      {!data ? <Wait error={error} retry={reload} /> : <>
        <Numbers t={data.total} days={days} />
        <p class="mut">{inBooks(data.total.output)} Counted since {date(data.since)}.{days.length > 1 && ' Lines show each day, up to the last 30.'}</p>
      </>}
    </section>
  )
}

const KINDS = [['user', 'Users'], ['key', 'API keys'], ['service', 'Service tokens']] as const
const SPANS = [['7d', '7 days'], ['30d', '30 days'], ['all', 'All time']] as const
const COLUMNS = [['name', 'Name'], ['owner', 'Owner'], ['input', 'Input'], ['output', 'Output'], ['total', 'Total'], ['requests', 'Requests'], ['last_used', 'Last used']] as const
type Column = (typeof COLUMNS)[number][0]

const value = (r: UsageRow, c: Column) => (c === 'total' ? r.input + r.output : r[c] ?? 0)
const isText = (c: Column) => c === 'name' || c === 'owner'

export function Tokens() {
  const [span, setSpan] = useState<(typeof SPANS)[number][0]>('all')
  const [kind, setKind] = useState<UsageRow['kind']>('user')
  const [by, setBy] = useState<{ column: Column; up: boolean }>({ column: 'total', up: false })
  const { data, error, reload } = useGet<Usage>('/usage?range=' + span, '', 10000)
  // The numbers stay while those of another range are on their way.
  const last = useRef<Usage | null>(null)
  if (data) last.current = data
  const shown = data ?? last.current
  if (!shown) return <Wait error={error} retry={reload} />
  const columns = COLUMNS.filter(([c]) => c !== 'owner' || kind === 'key')
  const sort = columns.some(([c]) => c === by.column) ? by : { column: 'total' as Column, up: false }
  const rows = shown.rows.filter((r) => r.kind === kind).sort((a, b) => {
    // What was removed has no name, so it stays at the end.
    if (a.removed !== b.removed) return a.removed ? 1 : -1
    const [x, y] = [value(a, sort.column), value(b, sort.column)]
    const order = isText(sort.column) ? String(x).localeCompare(String(y)) : Number(x) - Number(y)
    return (sort.up ? order : -order) || a.name.localeCompare(b.name)
  })
  // Names from A to Z first, numbers from the largest.
  const pick = (column: Column) => setBy({ column, up: sort.column === column ? !sort.up : isText(column) })
  return (
    <>
      <div class="r" role="group" aria-label="Time range">
        {SPANS.map(([id, name]) => <button key={id} type="button" class="b" aria-pressed={span === id} onClick={() => setSpan(id)}>{name}</button>)}
      </div>
      {error && <p class="err" role="alert">{error}</p>}
      <section class="pn c">
        <h2>{span === 'all' ? 'All time' : 'The last ' + SPANS.find(([id]) => id === span)![1]}</h2>
        <Numbers t={shown.total} />
        <p class="mut">From {plain(shown.total.requests, 'request')}. Counted since {date(shown.since)}. Input is everything the model read, also what it still knew from the message before.</p>
      </section>
      <section class="pn c">
        <div class="r">
          <div class="r" role="group" aria-label="Whose tokens">
            {KINDS.map(([id, name]) => <button key={id} type="button" class="b" aria-pressed={kind === id} onClick={() => setKind(id)}>{name}</button>)}
          </div>
          {/* On a phone the rows are cards, without the header row. */}
          <label class="r nw narrow"><span>Sort by</span><select class="in" value={sort.column} onChange={(e) => { const column = e.currentTarget.value as Column; setBy({ column, up: isText(column) }) }}>{columns.map(([c, name]) => <option key={c} value={c}>{name}</option>)}</select></label>
        </div>
        <p class="mut sm">{kind === 'user' ? 'Chats in the browser and everything a person’s API keys used.' : kind === 'key' ? 'This use is also part of the owner’s number under Users.' : 'Service tokens belong to no person, so their use is only here.'}</p>
        {rows.length ? <div class="tw"><table class="t cards num">
          <thead><tr>{columns.map(([c, name]) => (
            <th key={c} scope="col" aria-sort={sort.column === c ? (sort.up ? 'ascending' : 'descending') : 'none'}>
              <button type="button" class="sort" onClick={() => pick(c)}>{name}<span aria-hidden="true">{sort.column === c ? (sort.up ? '▲' : '▼') : ''}</span></button>
            </th>
          ))}</tr></thead>
          <tbody>{rows.map((r) => (
            <tr key={r.id || 'removed'}>
              <th scope="row">{r.removed ? <Chip>Removed</Chip> : r.name}</th>
              {kind === 'key' && <td data-l="Owner">{r.owner}</td>}
              <td data-l="Input">{num(r.input)}<Cost micro={r.input_cost} /></td><td data-l="Output">{num(r.output)}<Cost micro={r.output_cost} /></td><td data-l="Total"><b>{num(r.input + r.output)}</b><Cost micro={r.input_cost + r.output_cost} /></td><td data-l="Requests">{num(r.requests)}</td><td data-l="Last used">{ago(r.last_used)}</td>
            </tr>
          ))}</tbody>
        </table></div> : <p class="mut">{kind === 'key' ? 'No API keys yet.' : 'No service tokens yet.'}</p>}
      </section>
    </>
  )
}
