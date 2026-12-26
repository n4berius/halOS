// Charts drawn by hand: wide bars for what was usual in each stretch of time, with a line for the highest.
// Only the line is SVG. The rest is HTML, so that nothing stretches.
import { useRef, useState } from 'preact/hooks'
import type { EngineNow, History, Metrics } from './api'
import { bytes, num } from './format'

export type Range = 'live' | '5m' | '30m' | '1h' | '24h' | '7d' | '30d'
/** What the button says, and what it means. */
export const RANGES: [Range, string, string][] = [['live', 'Live', 'Live, the last 90 seconds'], ['5m', '5m', 'Last 5 minutes'], ['30m', '30m', 'Last 30 minutes'], ['1h', '1h', 'Last hour'], ['24h', '24h', 'Last 24 hours'], ['7d', '7d', 'Last 7 days'], ['30d', '30d', 'Last 30 days']]
/** How often a chart asks again, in milliseconds. Live moves with every reading. */
export const AGAIN: Record<Range, number> = { live: 2000, '5m': 5000, '30m': 10000, '1h': 10000, '24h': 60000, '7d': 60000, '30d': 60000 }
/** The chart's address. The server needs the browser's time zone to start long bars at midnight. */
export const historyOf = (range: Range) => '/metrics?range=' + range + '&zone=' + -new Date().getTimezoneOffset() * 60

type Field = Exclude<keyof Metrics, 't'>
export interface ChartDef {
  title: string
  help?: string // one line under the title, for those who don't know the word
  series: { field: Field; name: string; color?: string }[]
  show: (n: number) => string
  tick?: (n: number) => string
  max?: number // a fixed top, such as 100 percent
  none?: string // shown for zero
  off?: string // shown when there is no value
  // worked: idle time isn't in the average. count: the most at once. level: something that is always there. Both of these are a line
  kind?: 'worked' | 'count' | 'level'
}
const pct = (n: number) => num(n) + '%'
const speed = (n: number) => num(n, n < 10 ? 1 : 0) + ' tokens/s'
const rate = (n: number) => bytes(n) + '/s'
export const seconds = (n: number) => num(n, n < 10 ? 1 : 0) + ' s'
const compact = (n: number) => n >= 1e6 ? num(n / 1e6, 1) + 'M' : n >= 1000 ? num(n / 1000) + 'k' : num(n)
/** The engine charts worth showing: what the engine that runs now can fill, and what has readings
 *  from before. With no engine running nobody knows, so those that not every engine has stay out. */
export function engineCharts(now: EngineNow | null | undefined, data: History): ChartDef[] {
  const some: Field[] = ['draft_hit']
  return CHARTS.engine.filter(({ series: [{ field }] }) => data.highest[field] !== null || (now ? now.offers.includes(field) : !some.includes(field)))
}
export const CHARTS: Record<'engine' | 'system', ChartDef[]> = {
  engine: [
    { title: 'Writing speed', help: 'How fast replies are written. A token is about three quarters of a word.', series: [{ field: 'decode_tps', name: 'Writing speed' }], show: speed, tick: (n) => num(n), none: 'Idle', off: 'Engine off', kind: 'worked' },
    { title: 'Prompt reading speed', help: 'How fast the model reads what it is sent.', series: [{ field: 'prefill_tps', name: 'Prompt reading speed' }], show: speed, tick: (n) => num(n), none: 'Idle', off: 'Engine off', kind: 'worked' },
    { title: 'Wait for the first word', help: 'From the engine getting a request to the start of its reply. Long chats and large files make it longer.', series: [{ field: 'first_token_s', name: 'Wait' }], show: seconds, off: 'No replies' },
    { title: 'Replies being written', help: 'How many requests the engine works on at the same time.', series: [{ field: 'requests', name: 'Replies' }], show: (n) => num(n, 1), off: 'Engine off', kind: 'count' },
    { title: 'Waiting for a free slot', help: 'Requests in line. If this is often above zero, the machine has more to do than it can at once.', series: [{ field: 'queued', name: 'Waiting' }], show: (n) => num(n, 1), off: 'Engine off', kind: 'count' },
    { title: 'Conversation memory in use', help: 'Also called the KV cache. If it stays near 100%, give conversations more memory in the engine\'s settings.', series: [{ field: 'pool_used', name: 'In use' }], show: pct, max: 100, off: 'Engine off', kind: 'level' },
    { title: 'Prompt text reused', help: 'Text the model still remembered and did not have to read again. More is faster.', series: [{ field: 'cache_hit', name: 'Reused' }], show: pct, max: 100, off: 'Idle' },
    { title: 'Guesses that were right', help: 'Some models guess the next words to write faster. This is how many guesses held.', series: [{ field: 'draft_hit', name: 'Right' }], show: pct, max: 100, off: 'Idle' },
    { title: 'Longest request', help: 'The most tokens one request used, prompt and reply. Compare it with "Longest conversation" in the engine\'s settings.', series: [{ field: 'longest_tokens', name: 'Tokens' }], show: (n) => num(n), tick: compact, off: 'No requests', kind: 'count' },
  ],
  system: [
    { title: 'GPU busy', series: [{ field: 'gpu_busy', name: 'GPU' }], show: pct, max: 100 },
    { title: 'NPU busy', series: [{ field: 'npu_busy', name: 'NPU' }], show: pct, max: 100 },
    { title: 'Processor busy', series: [{ field: 'cpu_busy', name: 'Processor' }], show: pct, max: 100 },
    { title: 'Memory in use', series: [{ field: 'memory_used', name: 'Memory' }], show: (n) => num(n / 2 ** 30, 1) + ' GB', tick: (n) => num(n / 2 ** 30) + ' GB', kind: 'level' },
    { title: 'Power', series: [{ field: 'power_w', name: 'Power' }], show: (n) => num(n) + ' W' },
    { title: 'Temperature', series: [{ field: 'temp_c', name: 'Temperature' }], show: (n) => num(n) + ' °C', max: 100, kind: 'level' },
    { title: 'Drive reads', series: [{ field: 'disk_read', name: 'Reads' }], show: rate },
    { title: 'Network', series: [{ field: 'net_rx', name: 'Received' }, { field: 'net_tx', name: 'Sent', color: 'var(--s2)' }], show: rate },
  ],
}

// The next round number above n: 1, 2, 4, 5 or 8 times a power of ten (or of 1024 for memory).
function top(n: number, binary: boolean): number {
  const unit = binary ? 2 ** 30 : 1
  const v = n / unit || 1
  const p = 10 ** Math.floor(Math.log10(v))
  return ([1, 2, 4, 5, 8, 10].find((x) => x * p >= v * 1.001) ?? 10) * p * unit
}
const DAY = 86400
const clock = (t: number, seconds = false) => new Date(t * 1000).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit', ...(seconds && { second: '2-digit' }) })
const day = (t: number) => new Date(t * 1000).toLocaleDateString('en-US', { weekday: 'short', day: 'numeric', month: 'short' })
const today = (t: number) => day(t) === day(Date.now() / 1000)
/** The stretch of time that a bar stands for. */
const stretch = (t: number, step: number) => step >= DAY ? day(t) : (today(t) ? '' : day(t) + ', ') + (step < 60 ? clock(t, true) : clock(t) + ' to ' + clock(t + step))

/** One stretch of time, starting at t. `v` has a value for each series, null where there is none. */
export interface Slot { t: number; v: (number | null)[]; top?: number | null }
export interface Plot {
  title: string
  series: { name: string; color?: string }[]
  slots: Slot[] // in order. A stretch without data can be left out: the line goes to zero there
  from: number // when the first stretch starts
  end: number
  step: number // seconds
  show: (n: number) => string
  tick?: (n: number) => string // shorter, for the scale
  max?: number
  binary?: boolean // the scale counts in GiB
  none?: string // instead of zero
  off?: string // instead of no value
  gap?: string // where there is no slot
  line?: boolean // the values as a line, not as bars
  usual?: string // what a bar is when `top` is there too, such as "Average 40 W"
  most?: string // what `top` is, such as "Highest 90 W"
  head?: preact.ComponentChildren // beside the title
  note?: string // under the title, where the colors need no words
  help?: string // what the chart is about
  start?: string // the left end of the scale, if not a time
  fade?: boolean
}

/** A chart of bars, and of a line that goes on over all of it. Anywhere on it, the nearest bar tells its time and value. */
export function Bars(p: Plot) {
  const [at, setAt] = useState<number | null>(null)
  const box = useRef<HTMLDivElement>(null)
  const { step, from, series, show } = p
  const n = Math.max(1, Math.ceil((p.end - from) / step))
  const place = (s: Slot) => Math.round((s.t - from) / step)
  const known = new Map(p.slots.map((s) => [place(s), s]))
  const slots: (Slot & { gap?: boolean })[] = Array.from({ length: n }, (_, i) => known.get(i) ?? { t: from + i * step, v: series.map(() => null), gap: true })
  const all = slots.flatMap((s) => [...s.v, s.top ?? null]).filter((v) => v !== null)
  const some = all.length > 0
  const max = p.max ?? Math.max(top(Math.max(0, ...all), !!p.binary), show(1).length < 3 ? 2 : 0)
  const high = (v: number) => (Math.min(v, max) / max) * 100
  const tops = slots.some((s) => s.top != null)
  const near = (x: number) => {
    const r = box.current!.getBoundingClientRect(), want = ((x - r.left) / r.width) * n - 0.5
    const here = Math.max(0, Math.min(n - 1, Math.round(want)))
    // On a phone a bar is thinner than a finger, so one right beside counts too.
    const bar = (i: number) => slots[i]?.v.some((v) => v)
    setAt(bar(here) ? here : [here + Math.sign(want - here), here - Math.sign(want - here)].find(bar) ?? here)
  }
  const path = (value: (s: Slot) => number | null | undefined) => slots.map((s, i) => (i ? 'L' : 'M') + (i + 0.5) + ' ' + (100 - high(value(s) ?? 0)).toFixed(2)).join('') + (n === 1 ? 'h0' : '')
  // Under a line, so that it reads as an amount.
  const area = (k: number) => path((s) => s.v[k]) + `L${n - 0.5} 100L0.5 100Z`
  const color = (k: number) => series[k].color ?? 'var(--s1)'
  const h = at !== null ? slots[at] : undefined
  const hx = h ? ((place(h) + 0.5) / n) * 100 : 0
  const dot = (v: number | null | undefined, c: string) => <i class="dot" style={{ left: hx + '%', bottom: high(v ?? 0) + '%', background: c }} />
  const word = (s: Slot & { gap?: boolean }, v: number | null) => s.gap ? p.gap ?? 'No data' : v === null ? p.off ?? 'No reading' : v === 0 && p.none ? p.none : show(v)
  const same = h && (h.gap || h.v.every((v) => word(h, v) === word(h, h.v[0]) && !v))
  return (
    <section class="pn chart">
      <div class="r nw"><h3 class="fill">{p.title}</h3>{p.head}</div>
      {p.help && <p class="mut sm help">{p.help}</p>}
      <div class="r sm keys">
        {series.length > 1 || tops ? series.map((s, k) => <span key={s.name}><span class="key" style={{ background: color(k) }} />{tops ? p.usual ?? s.name : s.name}</span>) : <span>{p.note || '\u00a0'}</span>}
        {tops && <span><span class="lkey" style={{ background: 'var(--s2)' }} />{p.most ?? 'Highest'}</span>}
      </div>
      <div ref={box} class={'plot' + (p.fade ? ' fade' : '')} tabIndex={some ? 0 : undefined} role="img" aria-label={p.title + '. ' + (some ? [p.note, tops && p.usual, tops && p.most].filter(Boolean).map((x) => x + '. ').join('') + 'Use the left and right arrow keys to read values.' : 'No data yet.')}
        onPointerMove={(e) => some && near(e.clientX)} onPointerDown={(e) => some && near(e.clientX)}
        onPointerLeave={(e) => { if (e.pointerType === 'mouse') setAt(null) }} onBlur={() => setAt(null)}
        onKeyDown={(e) => {
          const by = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0
          if (!by || !some) return
          e.preventDefault()
          setAt(Math.max(0, Math.min(n - 1, (at ?? n) + by)))
        }}>
        <i class="grid" style={{ top: 0 }} /><i class="grid" style={{ top: '50%' }} /><i class="grid" style={{ top: '100%' }} />
        {h && <i class="band" style={{ left: (place(h) / n) * 100 + '%', width: 100 / n + '%' }} />}
        {!p.line && slots.map((s) => <div key={s.t} class="slot" style={{ left: (place(s) / n) * 100 + '%', width: 100 / n + '%' }}>
          {s.v.map((v, k) => <i key={k} style={{ height: v ? `max(3px, ${high(v)}%)` : 0, background: color(k) }} />)}
        </div>)}
        {(p.line || tops) && <svg viewBox={`0 0 ${n} 100`} preserveAspectRatio="none" aria-hidden="true">
          {p.line && series.map((_, k) => <path key={'a' + k} d={area(k)} fill={color(k)} opacity=".18" />)}
          {p.line && series.map((_, k) => <path key={k} d={path((s) => s.v[k])} class="ln" stroke={color(k)} />)}
          {tops && <path d={path((s) => s.top)} class="ln" stroke="var(--s2)" />}
        </svg>}
        {h && p.line && series.map((_, k) => dot(h.v[k], color(k)))}
        {h && tops && dot(h.top, 'var(--s2)')}
        {!some && <div class="empty">No data yet</div>}
        {some && [max, max / 2, 0].map((v, i) => <span key={i} class="tick" style={{ top: i * 50 + '%' }}>{(p.tick ?? show)(v)}</span>)}
        {h && <div class="tip" style={hx < 50 ? { left: hx - 50 / n + '%' } : { right: 100 - hx - 50 / n + '%' }}>
          <div>{stretch(h.t, step)}</div>
          {same ? <div><b>{word(h, h.v[0])}</b></div> : <>
            {h.v.map((v, k) => <div key={k}>{series.length > 1 && <span class="key" style={{ background: color(k) }} />}{series.length > 1 ? series[k].name : h.top != null ? 'Average' : ''}<b>{word(h, v)}</b></div>)}
            {h.top != null && <div>Highest<b>{show(h.top)}</b></div>}
          </>}
        </div>}
      </div>
      <div class="r nw mut sm ends"><span>{p.start ?? (today(from) && step < DAY ? '' : day(from) + (step < DAY ? ', ' : '')) + (step < DAY ? clock(from, step < 30) : '')}</span><span>{step < DAY ? 'Now' : 'Today'}</span></div>
    </section>
  )
}

/** One of the readings that halOS keeps of the machine and the engine. */
export function Chart({ def, data, fade }: { def: ChartDef; data: History | null | undefined; fade?: boolean }) {
  const { series, show, kind } = def
  const one = series.length === 1, f = series[0].field
  const value = (m: Metrics | null | undefined, k: Field) => m?.[k] ?? null
  const usual = value(data?.average, f), most = value(data?.highest, f), now = series.map((s) => value(data?.now, s.field))
  const idle = (v: number | null) => v === null ? def.off ?? 'No reading' : v === 0 && def.none ? def.none : show(v)
  const tops = one && kind !== 'count' && kind !== 'level'
  // The longest of anything is its highest, and counts of replies start the scale at 2.
  const most_tokens = f === 'longest_tokens'
  const known = one && usual !== null && most !== null
  const mean = known ? (kind === 'worked' ? 'Average while busy ' : 'Average ') + show(usual) : 'Average', peak = known ? 'Highest ' + show(most) : 'Highest'
  const note = !known ? '' : kind === 'count' ? (most ? (most_tokens ? 'The longest was ' + show(most) + ' tokens' : 'At most ' + show(most) + ' at once') : 'None in this time') : kind === 'level' ? mean + ', highest ' + show(most) : most ? '' : 'Idle in this time'
  return (
    <Bars title={def.title} help={def.help} series={series} show={show} tick={def.tick} max={kind === 'count' && !most_tokens ? Math.max(2, Math.ceil((most ?? 0) / 2) * 2) : def.max} none={def.none} off={def.off} gap="halOS was off" binary={f === 'memory_used'} line={kind === 'level' || kind === 'count' || !one} usual={mean} most={peak} note={note} fade={fade}
      from={data?.from ?? 0} end={data?.end ?? 1} step={data?.step ?? 1}
      slots={(data?.points ?? []).map((m, i) => ({ t: m.t, v: series.map((s) => m[s.field]), ...(tops && { top: value(data!.tops[i], f) }) }))}
      head={!data?.points.length ? '' : one ? <b class="now">{idle(now[0])}</b> : <span class="r sm" style={{ gap: '4px 16px', justifyContent: 'flex-end' }}>{series.map((s, i) => <span key={s.name}>{s.name} <b>{idle(now[i])}</b></span>)}</span>} />
  )
}

/** The same numbers as a table. */
export function HistoryTable({ defs, data }: { defs: ChartDef[]; data: History }) {
  const cols = defs.flatMap((d) => d.series.map((s) => ({ ...s, show: d.show, none: d.none, off: d.off, title: d.series.length > 1 ? d.title + ', ' + s.name.toLowerCase() : d.title })))
  const rows = [...data.points].reverse()
  if (!rows.length) return <section class="pn"><p class="mut">No data yet</p></section>
  return (
    <section class="pn c"><p class="mut sm">Each row is the average over that time, newest first. Speeds leave out the time when the engine was idle, and for replies and waiting it is the most at once.</p>
      <div class="tw"><table class="t num" style={{ minWidth: cols.length * 120 + 'px' }}>
        <thead><tr><th scope="col">Time</th>{cols.map((c) => <th key={c.field} scope="col">{c.title}</th>)}</tr></thead>
        <tbody>{rows.map((m) => (
          <tr key={m.t}><th scope="row">{stretch(m.t, data.step)}</th>{cols.map((c) => {
            const v = m[c.field]
            return <td key={c.field}>{v === null || (v === 0 && c.none) ? <span class="mut">{v === null ? c.off ?? 'None' : c.none}</span> : c.show(v)}</td>
          })}</tr>))}</tbody>
      </table></div>
    </section>
  )
}
