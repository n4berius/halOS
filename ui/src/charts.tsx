// Line charts drawn by hand. The line is SVG, the words around it are HTML so that they never stretch.
import { useState } from 'preact/hooks'
import type { Metrics } from './api'
import { bytes, num } from './format'

export type Range = '1h' | '24h' | '7d'
export const RANGES: [Range, string][] = [['1h', 'Last hour'], ['24h', 'Last 24 hours'], ['7d', 'Last 7 days']]
const SECONDS = { '1h': 3600, '24h': 86400, '7d': 604800 }
const START = { '1h': '1 hour ago', '24h': '24 hours ago', '7d': '7 days ago' }

type Field = Exclude<keyof Metrics, 't'>
export interface ChartDef {
  title: string
  series: { field: Field; name: string; color?: string }[]
  show: (n: number) => string
  tick?: (n: number) => string
  max?: number // a fixed top, such as 100 percent
  none?: string // shown as the current value when there is none
}
const pct = (n: number) => num(n) + '%'
const speed = (n: number) => num(n, n < 10 ? 1 : 0) + ' tokens/s'
const rate = (n: number) => bytes(n) + '/s'
export const CHARTS: Record<'engine' | 'system', ChartDef[]> = {
  engine: [
    { title: 'Writing speed', series: [{ field: 'decode_tps', name: 'Writing speed' }], show: speed, tick: (n) => num(n), none: 'Idle' },
    { title: 'Prompt reading speed', series: [{ field: 'prefill_tps', name: 'Prompt reading speed' }], show: speed, tick: (n) => num(n), none: 'Idle' },
    { title: 'Replies being written', series: [{ field: 'requests', name: 'Replies' }], show: (n) => num(n, 1) },
    { title: 'Waiting for a free slot', series: [{ field: 'queued', name: 'Waiting' }], show: (n) => num(n, 1) },
    { title: 'Conversation memory in use', series: [{ field: 'pool_used', name: 'In use' }], show: pct, max: 100 },
    { title: 'Prompt text reused', series: [{ field: 'cache_hit', name: 'Reused' }], show: pct, max: 100, none: 'Idle' },
  ],
  system: [
    { title: 'GPU busy', series: [{ field: 'gpu_busy', name: 'GPU' }], show: pct, max: 100 },
    { title: 'NPU busy', series: [{ field: 'npu_busy', name: 'NPU' }], show: pct, max: 100 },
    { title: 'Processor busy', series: [{ field: 'cpu_busy', name: 'Processor' }], show: pct, max: 100 },
    { title: 'Memory in use', series: [{ field: 'memory_used', name: 'Memory' }], show: (n) => num(n / 2 ** 30, 1) + ' GB', tick: (n) => num(n / 2 ** 30) + ' GB' },
    { title: 'Power', series: [{ field: 'power_w', name: 'Power' }], show: (n) => num(n) + ' W' },
    { title: 'Temperature', series: [{ field: 'temp_c', name: 'Temperature' }], show: (n) => num(n) + ' °C', max: 100 },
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
const when = (t: number, range: Range) => new Date(t * 1000).toLocaleString('en-US', range === '1h' ? { hour: 'numeric', minute: '2-digit' } : range === '24h' ? { weekday: 'short', hour: 'numeric', minute: '2-digit' } : { weekday: 'short', day: 'numeric', month: 'short', hour: 'numeric', minute: '2-digit' })

export function LineChart({ def, points, range, loading }: { def: ChartDef; points: Metrics[]; range: Range; loading?: boolean }) {
  const [hover, setHover] = useState<number | null>(null)
  const span = SECONDS[range]
  const end = Math.max(points.at(-1)?.t ?? 0, Date.now() / 1000 - (range === '1h' ? 60 : 1800))
  const start = end - span
  const pts = points.filter((p) => p.t >= start)
  const all = pts.flatMap((p) => def.series.map((s) => p[s.field])).filter((v) => v !== null)
  const max = def.max ?? Math.max(top(Math.max(0, ...all), def.series[0].field === 'memory_used'), def.show(1).length < 3 ? 2 : 1)
  const x = (t: number) => ((t - start) / span) * 600
  const y = (v: number) => 129 - (Math.min(v, max) / max) * 128
  const steps = pts.slice(1).map((p, i) => p.t - pts[i].t).sort((a, b) => a - b)
  const gap = (steps[Math.floor(steps.length / 2)] ?? span) * 3.5

  const line = (f: Field) => {
    let d = '', pen = false, prev = 0
    for (const p of pts) {
      const v = p[f]
      if (v === null) { pen = false; continue }
      const at = x(p.t).toFixed(1) + ' ' + y(v).toFixed(1)
      // "h0" draws a dot for a reading that stands alone.
      d += pen && p.t - prev <= gap ? 'L' + at : 'M' + at + 'h0'
      pen = true
      prev = p.t
    }
    return d
  }
  const last = def.series.map((s) => pts.at(-1)?.[s.field] ?? null)
  const average = all.reduce((a, b) => a + b, 0) / all.length
  const stats = all.length && def.series.length === 1 ? 'Average ' + def.show(average) + ', highest ' + def.show(Math.max(...all)) : ''
  const near = (clientX: number, box: DOMRect) => {
    const t = start + ((clientX - box.left) / box.width) * span
    let best = 0
    pts.forEach((p, i) => { if (Math.abs(p.t - t) < Math.abs(pts[best].t - t)) best = i })
    setHover(pts.length ? best : null)
  }
  const h = hover !== null ? pts[hover] : undefined
  const hx = h ? (x(h.t) / 600) * 100 : 0
  const tick = def.tick ?? def.show

  return (
    <section class="pn" style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <div class="r nw"><h3 class="fill">{def.title}</h3>
        {def.series.length === 1 ? <b style={{ fontSize: '22px', whiteSpace: 'nowrap' }}>{last[0] === null ? (all.length ? def.none ?? 'No reading' : '') : def.show(last[0])}</b>
          : all.length > 0 && <div class="r sm" style={{ gap: '4px 16px', justifyContent: 'flex-end' }}>{def.series.map((s, i) => <span key={s.field} class="r nw" style={{ gap: '6px' }}><span class="lkey" style={{ background: s.color ?? 'var(--s1)' }} /><span class="mut">{s.name}</span><b>{last[i] === null ? 'None' : def.show(last[i])}</b></span>)}</div>}
      </div>
      <div class={'plot' + (loading ? ' fade' : '')} tabIndex={all.length ? 0 : undefined} role="img" aria-label={def.title + '. ' + (all.length ? stats || 'Use the left and right arrow keys to read values.' : 'No data yet.')}
        onPointerMove={(e) => all.length && near(e.clientX, e.currentTarget.getBoundingClientRect())} onPointerDown={(e) => all.length && near(e.clientX, e.currentTarget.getBoundingClientRect())}
        onPointerLeave={() => setHover(null)} onBlur={() => setHover(null)}
        onKeyDown={(e) => {
          const by = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0
          if (!by || !pts.length) return
          e.preventDefault()
          setHover(Math.max(0, Math.min(pts.length - 1, (hover ?? pts.length) + by)))
        }}>
        <svg viewBox="0 0 600 130" preserveAspectRatio="none" aria-hidden="true">
          <path d="M0 1H600M0 65H600M0 129H600" stroke="var(--ln)" vector-effect="non-scaling-stroke" />
          {def.series.map((s) => <path key={s.field} d={line(s.field)} fill="none" stroke={s.color ?? 'var(--s1)'} stroke-width="2" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke" />)}
        </svg>
        {all.length === 0 && <div class="empty">No data yet</div>}
        {all.length > 0 && [[max, 1], [max / 2, 65], [0, 129]].map(([v, at]) => <span key={at} class="tick" style={{ top: at + 'px' }}>{tick(v)}</span>)}
        {h && <>
          <div class="cross" style={{ left: hx + '%' }} />
          <div class="tip" style={hx < 50 ? { left: `calc(${hx}% + 8px)` } : { right: `calc(${100 - hx}% + 8px)` }}>
            {def.series.map((s) => { const v = h[s.field]; return <div key={s.field}>{def.series.length > 1 && <span class="lkey" style={{ background: s.color ?? 'var(--s1)' }} />}<b>{v === null ? 'No reading' : def.show(v)}</b>{def.series.length > 1 && s.name}</div> })}
            <div>{when(h.t, range)}</div>
          </div>
        </>}
      </div>
      <div class="r nw mut sm"><span style={{ whiteSpace: 'nowrap' }}>{START[range]}</span><span class="sp" /><span class="stats">{stats}</span><span class="sp" /><span>Now</span></div>
    </section>
  )
}

// The same numbers as a table, averaged into at most 24 rows.
export function MetricsTable({ defs, points, range }: { defs: ChartDef[]; points: Metrics[]; range: Range }) {
  const cols = defs.flatMap((d) => d.series.map((s) => ({ ...s, show: d.show, title: d.series.length > 1 ? d.title + ', ' + s.name.toLowerCase() : d.title })))
  const size = Math.max(1, Math.ceil(points.length / 24))
  const rows: Metrics[][] = []
  for (let i = points.length; i > 0; i -= size) rows.push(points.slice(Math.max(0, i - size), i))
  if (!rows.length) return <section class="pn"><p class="mut">No data yet</p></section>
  return (
    <section class="pn c"><p class="mut sm">Each row is the average of the readings up to that time, newest first.</p>
      <div class="tw"><table class="t num" style={{ minWidth: cols.length * 120 + 'px' }}>
        <thead><tr><th scope="col">Time</th>{cols.map((c) => <th key={c.field} scope="col">{c.title}</th>)}</tr></thead>
        <tbody>{rows.map((g) => (
          <tr key={g.at(-1)!.t}><th scope="row">{when(g.at(-1)!.t, range)}</th>{cols.map((c) => {
            const v = g.map((p) => p[c.field]).filter((n) => n !== null)
            return <td key={c.field}>{v.length ? c.show(v.reduce((a, b) => a + b, 0) / v.length) : <span class="mut">None</span>}</td>
          })}</tr>))}</tbody>
      </table></div>
    </section>
  )
}
