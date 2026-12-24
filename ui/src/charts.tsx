// Charts drawn by hand: wide bars for what was usual in each stretch of time, with a line for the highest.
// Only the line is SVG. The rest is HTML, so that nothing stretches.
import { useRef, useState } from 'preact/hooks'
import type { History, Metrics } from './api'
import { bytes, num } from './format'

export type Range = '1h' | '24h' | '7d'
export const RANGES: [Range, string][] = [['1h', 'Last hour'], ['24h', 'Last 24 hours'], ['7d', 'Last 7 days']]
/** The chart's address. The server needs the browser's time zone to start long bars at midnight. */
export const historyOf = (range: Range) => '/metrics?range=' + range + '&zone=' + -new Date().getTimezoneOffset() * 60

type Field = Exclude<keyof Metrics, 't'>
export interface ChartDef {
  title: string
  series: { field: Field; name: string; color?: string }[]
  show: (n: number) => string
  tick?: (n: number) => string
  max?: number // a fixed top, such as 100 percent
  none?: string // shown when there is no value
  // worked: idle time isn't in the average. count: a bar is the most at once. level: something that is always there, as a line
  kind?: 'worked' | 'count' | 'level'
}
const pct = (n: number) => num(n) + '%'
const speed = (n: number) => num(n, n < 10 ? 1 : 0) + ' tokens/s'
const rate = (n: number) => bytes(n) + '/s'
export const CHARTS: Record<'engine' | 'system', ChartDef[]> = {
  engine: [
    { title: 'Writing speed', series: [{ field: 'decode_tps', name: 'Writing speed' }], show: speed, tick: (n) => num(n), none: 'Idle', kind: 'worked' },
    { title: 'Prompt reading speed', series: [{ field: 'prefill_tps', name: 'Prompt reading speed' }], show: speed, tick: (n) => num(n), none: 'Idle', kind: 'worked' },
    { title: 'Replies being written', series: [{ field: 'requests', name: 'Replies' }], show: (n) => num(n, 1), kind: 'count' },
    { title: 'Waiting for a free slot', series: [{ field: 'queued', name: 'Waiting' }], show: (n) => num(n, 1), kind: 'count' },
    { title: 'Conversation memory in use', series: [{ field: 'pool_used', name: 'In use' }], show: pct, max: 100, kind: 'level' },
    { title: 'Prompt text reused', series: [{ field: 'cache_hit', name: 'Reused' }], show: pct, max: 100, none: 'Idle' },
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
const clock = (t: number) => new Date(t * 1000).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' })
const day = (t: number) => new Date(t * 1000).toLocaleDateString('en-US', { weekday: 'short', day: 'numeric', month: 'short' })
const today = (t: number) => day(t) === day(Date.now() / 1000)
/** The stretch of time that a bar stands for. */
const stretch = (t: number, step: number) => step >= DAY ? day(t) : (today(t) ? '' : day(t) + ', ') + clock(t) + ' to ' + clock(t + step)

/** One stretch of time, starting at t. `v` has a value for each series, null where there is none. */
export interface Slot { t: number; v: (number | null)[]; top?: number | null }
export interface Plot {
  title: string
  series: { name: string; color?: string }[]
  slots: Slot[] // in order. A stretch without data can be left out
  from: number // when the first stretch starts
  end: number
  step: number // seconds
  show: (n: number) => string
  tick?: (n: number) => string // shorter, for the scale
  max?: number
  binary?: boolean // the scale counts in GiB
  none?: string
  line?: boolean // the values as a line, not as bars
  usual?: string // what a bar is when `top` is there too, such as "Average 40 W"
  most?: string // what `top` is, such as "Highest 90 W"
  head?: preact.ComponentChildren // beside the title
  note?: string // under the title, where the colors need no words
  start?: string // the left end of the scale, if not a time
  fade?: boolean
}

/** A chart of bars. Anywhere on it, the nearest bar with data tells its time and value. */
export function Bars(p: Plot) {
  const [at, setAt] = useState<number | null>(null)
  const box = useRef<HTMLDivElement>(null)
  const { slots, step, from, series, show } = p
  const n = Math.max(1, Math.ceil((p.end - from) / step))
  const place = (s: Slot) => Math.round((s.t - from) / step)
  const all = slots.flatMap((s) => [...s.v, s.top ?? null]).filter((v) => v !== null)
  const some = all.length > 0
  const max = p.max ?? Math.max(top(Math.max(0, ...all), !!p.binary), show(1).length < 3 ? 2 : 0)
  const high = (v: number) => (Math.min(v, max) / max) * 100
  const tops = slots.some((s) => s.top != null)
  const near = (x: number) => {
    const r = box.current!.getBoundingClientRect(), want = ((x - r.left) / r.width) * n - 0.5
    let best: number | null = null
    // Where nothing is drawn there is nothing to point at.
    const drawn = (s: Slot) => s.v.some((v) => v !== null && (p.line || v > 0))
    const any = slots.some(drawn)
    slots.forEach((s, i) => { if ((any ? drawn(s) : s.v.some((v) => v !== null)) && (best === null || Math.abs(place(s) - want) < Math.abs(place(slots[best]) - want))) best = i })
    setAt(best)
  }
  const path = (value: (s: Slot) => number | null | undefined) => {
    let d = '', before = -2
    for (const s of slots) {
      const v = value(s), i = place(s)
      if (v == null) continue
      d += (i === before + 1 ? 'L' : 'M') + (i + 0.5) + ' ' + (100 - high(v)).toFixed(2)
      before = i
    }
    return d
  }
  // Under a line, so that it reads as an amount.
  const area = (k: number) => path((s) => s.v[k]).split('M').filter(Boolean).map((d) => { const x = d.split('L').map((q) => q.split(' ')[0]); return `M${x[0]} 100L${d}L${x.at(-1)} 100Z` }).join('')
  const color = (k: number) => series[k].color ?? 'var(--s1)'
  const h = at !== null ? slots[at] : undefined
  const hx = h ? ((place(h) + 0.5) / n) * 100 : 0
  const dots = (value: (s: Slot) => number | null | undefined, c: string) => slots.map((s) => { const v = value(s); return v == null ? null : <i key={s.t} class="dot" style={{ left: ((place(s) + 0.5) / n) * 100 + '%', bottom: high(v) + '%', background: c }} /> })
  return (
    <section class="pn chart">
      <div class="r nw"><h3 class="fill">{p.title}</h3>{p.head}</div>
      <div class="r sm keys">
        {series.length > 1 || tops ? series.map((s, k) => <span key={s.name}><span class="key" style={{ background: color(k) }} />{tops ? p.usual ?? s.name : s.name}</span>) : <span>{p.note || '\u00a0'}</span>}
        {tops && <span><span class="lkey" style={{ background: 'var(--s2)' }} />{p.most ?? 'Highest'}</span>}
      </div>
      <div ref={box} class={'plot' + (p.fade ? ' fade' : '')} tabIndex={some ? 0 : undefined} role="img" aria-label={p.title + '. ' + (some ? [p.note, tops && p.usual, tops && p.most].filter(Boolean).map((x) => x + '. ').join('') + 'Use the left and right arrow keys to read values.' : 'No data yet.')}
        onPointerMove={(e) => some && near(e.clientX)} onPointerDown={(e) => some && near(e.clientX)}
        onPointerLeave={(e) => { if (e.pointerType === 'mouse') setAt(null) }} onBlur={() => setAt(null)}
        onKeyDown={(e) => {
          const by = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0
          if (!by || !slots.length) return
          e.preventDefault()
          setAt(Math.max(0, Math.min(slots.length - 1, (at ?? slots.length) + by)))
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
        {p.line && series.map((_, k) => dots((s) => s.v[k], color(k)))}
        {tops && dots((s) => s.top, 'var(--s2)')}
        {!some && <div class="empty">No data yet</div>}
        {some && [max, max / 2, 0].map((v, i) => <span key={i} class="tick" style={{ top: i * 50 + '%' }}>{(p.tick ?? show)(v)}</span>)}
        {h && <div class="tip" style={hx < 50 ? { left: `calc(${hx + 50 / n}% + 8px)` } : { right: `calc(${100 - hx + 50 / n}% + 8px)` }}>
          <div>{stretch(h.t, step)}</div>
          {h.v.map((v, k) => <div key={k}>{series.length > 1 && <span class="key" style={{ background: color(k) }} />}{series.length > 1 ? series[k].name : h.top != null ? 'Average' : ''}<b>{v === null || (v === 0 && p.none) ? p.none ?? 'No reading' : show(v)}</b></div>)}
          {h.top != null && <div>Highest<b>{show(h.top)}</b></div>}
        </div>}
      </div>
      <div class="r nw mut sm ends"><span>{p.start ?? (today(from) && step < DAY ? '' : day(from) + (step < DAY ? ', ' : '')) + (step < DAY ? clock(from) : '')}</span><span>{step < DAY ? 'Now' : 'Today'}</span></div>
    </section>
  )
}

/** One of the readings that halOS keeps of the machine and the engine. */
export function Chart({ def, data, fade }: { def: ChartDef; data: History | null | undefined; fade?: boolean }) {
  const { series, show, kind } = def
  const one = series.length === 1, f = series[0].field
  const value = (m: Metrics | null | undefined, k: Field) => m?.[k] ?? null
  const usual = value(data?.average, f), most = value(data?.highest, f), now = series.map((s) => value(data?.now, s.field))
  const idle = (v: number | null) => v === null || (v === 0 && def.none) ? def.none ?? 'No reading' : show(v)
  // The line has no point where the engine was idle.
  const tops = one && kind !== 'count' && kind !== 'level'
  const known = one && usual !== null && most !== null
  const mean = known ? (kind === 'worked' ? 'Average while busy ' : 'Average ') + show(usual) : 'Average', peak = known ? 'Highest ' + show(most) : 'Highest'
  const note = !known ? '' : kind === 'count' ? (most ? 'At most ' + show(most) + ' at once' : 'None in this time') : kind === 'level' ? mean + ', highest ' + show(most) : most ? '' : 'Idle in this time'
  return (
    <Bars title={def.title} series={series} show={show} tick={def.tick} max={def.max} none={def.none} binary={f === 'memory_used'} line={kind === 'level'} usual={mean} most={peak} note={note} fade={fade}
      from={data?.from ?? 0} end={data?.end ?? 1} step={data?.step ?? 1}
      slots={(data?.points ?? []).map((m, i) => ({ t: m.t, v: series.map((s) => m[s.field]), ...(tops && { top: value(data!.tops[i], f) || null }) }))}
      head={!data?.points.length ? '' : one ? <b class="now">{idle(now[0])}</b> : <span class="r sm" style={{ gap: '4px 16px', justifyContent: 'flex-end' }}>{series.map((s, i) => <span key={s.name}>{s.name} <b>{idle(now[i])}</b></span>)}</span>} />
  )
}

/** The same numbers as a table. */
export function HistoryTable({ defs, data }: { defs: ChartDef[]; data: History }) {
  const cols = defs.flatMap((d) => d.series.map((s) => ({ ...s, show: d.show, none: d.none, title: d.series.length > 1 ? d.title + ', ' + s.name.toLowerCase() : d.title })))
  const rows = [...data.points].reverse()
  if (!rows.length) return <section class="pn"><p class="mut">No data yet</p></section>
  return (
    <section class="pn c"><p class="mut sm">Each row is the average over that time, newest first. Speeds leave out the time when the engine was idle, and for replies and waiting it is the most at once.</p>
      <div class="tw"><table class="t num" style={{ minWidth: cols.length * 120 + 'px' }}>
        <thead><tr><th scope="col">Time</th>{cols.map((c) => <th key={c.field} scope="col">{c.title}</th>)}</tr></thead>
        <tbody>{rows.map((m) => (
          <tr key={m.t}><th scope="row">{stretch(m.t, data.step)}</th>{cols.map((c) => {
            const v = m[c.field]
            return <td key={c.field}>{v === null || (v === 0 && c.none) ? <span class="mut">{c.none ?? 'None'}</span> : c.show(v)}</td>
          })}</tr>))}</tbody>
      </table></div>
    </section>
  )
}
