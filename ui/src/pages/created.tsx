// What was made beside text: how many of what, how long it took and what electricity it used.
import { useRef, useState } from 'preact/hooks'
import type { Created as Data, CreatedTally } from '../api'
import { Bars } from '../charts'
import { energy, num, took } from '../format'
import { useMoney } from '../money'
import { useGet } from '../store'
import { Wait } from '../ui'

const DAY = 86400
const SPANS = [['7d', '7 days'], ['30d', '30 days'], ['all', 'All time']] as const
export const MADE: Record<Data['kinds'][number]['kind'], string> = {
  picture: 'Pictures', music: 'Music', sound: 'Sound effects', speech: 'Speech', transcript: 'Written-down recordings', mesh: '3D models', video: 'Videos',
}
const GONE = { user: 'Removed users', key: 'Removed API keys', service: 'Removed service tokens' }
const who = (p: Data['people'][number]) => p.removed ? GONE[p.kind] : p.kind === 'user' ? p.name : p.name + (p.kind === 'key' ? ' (API key)' : ' (service token)')

type Row = CreatedTally & { label: string }

function Table({ first, rows }: { first: string; rows: Row[] }) {
  const { local } = useMoney()
  const cost = rows.some((r) => r.cost !== null)
  const unknown = <span class="mut">Not known</span>
  return (
    <div class="tw"><table class="t num cards">
      <thead><tr><th scope="col">{first}</th><th scope="col">Made</th><th scope="col">Average time</th><th scope="col">Electricity</th>{cost && <th scope="col">Cost</th>}<th scope="col">Didn’t work</th></tr></thead>
      <tbody>{rows.map((r) => (
        <tr key={r.label}>
          <th scope="row">{r.label}</th>
          <td data-l="Made">{num(r.made)}</td>
          <td data-l="Average time">{r.average_s === null ? unknown : took(r.average_s)}</td>
          <td data-l="Electricity">{r.kwh === null ? unknown : energy(r.kwh)}</td>
          {cost && <td data-l="Cost">{r.cost === null ? unknown : local(r.cost)}</td>}
          <td data-l="Didn’t work">{num(r.failed)}</td>
        </tr>
      ))}</tbody>
    </table></div>
  )
}

export function Created() {
  const [span, setSpan] = useState<(typeof SPANS)[number][0]>('30d')
  const { data, error, reload } = useGet<Data>('/made?range=' + span, '', 10000)
  const { local } = useMoney()
  // The numbers stay while those of another range are on their way.
  const last = useRef<Data | null>(null)
  if (data) last.current = data
  const d = data ?? last.current
  if (!d) return <Wait error={error} retry={reload} />
  const t = d.total
  // The days are those of UTC, shown as dates.
  const at = (day: number) => { const x = new Date(day * DAY * 1000); return Math.floor(new Date(x.getUTCFullYear(), x.getUTCMonth(), x.getUTCDate()).getTime() / 1000) }
  const from = at(d.days[0].day)
  return (
    <>
      <div class="r" role="group" aria-label="Time range">
        {SPANS.map(([id, name]) => <button key={id} type="button" class={'b' + (span === id ? ' p' : '')} aria-pressed={span === id} onClick={() => setSpan(id)}>{name}</button>)}
      </div>
      {error && <p class="err" role="alert">{error}</p>}
      <section class="pn c">
        <h2>{span === 'all' ? 'All time' : 'The last ' + SPANS.find(([id]) => id === span)![1]}</h2>
        {t.made + t.failed + t.stopped === 0 ? <p class="mut lead">Nothing was made in this time. Pictures, music, sound effects, speech, written-down recordings and 3D models are counted here.</p> : <>
          <dl class="tally even">
            <div><dt>Made</dt><dd class="big">{num(t.made)}</dd></div>
            <div><dt>Time spent making</dt><dd>{took(t.seconds)}</dd></div>
            {t.kwh !== null && <div><dt>Electricity</dt><dd>{energy(t.kwh)}{t.cost !== null && <span class="cost"> ({local(t.cost)})</span>}</dd></div>}
            <div><dt>Didn’t work</dt><dd>{num(t.failed)}{t.stopped > 0 && <span class="mut sm"> and {num(t.stopped)} stopped</span>}</dd></div>
          </dl>
          <p class="mut sm">Electricity is an estimate of what the whole machine used while each one was being made. The programs that make these don’t count tokens. ComfyUI’s work is counted, without time or electricity.</p>
        </>}
      </section>
      {t.made > 0 && <>
        <Bars title="Made each day" series={[{ name: 'Made' }]} slots={d.days.map((x, i) => ({ t: from + i * DAY, v: [x.made] }))} from={from} end={from + d.days.length * DAY} step={DAY} show={(n) => num(n)} none="Nothing" note={span === 'all' ? 'The last 30 days' : undefined} />
      </>}
      {d.kinds.length > 0 && <>
        <section class="pn c"><h2>By kind</h2><Table first="Kind" rows={d.kinds.map((r) => ({ ...r, label: MADE[r.kind] }))} /></section>
        <section class="pn c"><h2>By model</h2><Table first="Model" rows={d.models.map((r) => ({ ...r, label: r.model }))} /></section>
        <section class="pn c"><h2>By person and API key</h2><Table first="Name" rows={d.people.map((r) => ({ ...r, label: who(r) }))} /></section>
      </>}
    </>
  )
}
