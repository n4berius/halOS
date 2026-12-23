import type { System } from '../api'
import { bytes } from '../format'
import { useGet } from '../store'
import { num, plain } from '../format'
import { Chip, Segments, Wait } from '../ui'

export function Storage() {
  const { data, error, reload } = useGet<System>('/system', '', 30000)
  if (!data) return <Wait error={error} retry={reload} />
  const { total, free, models } = data.disk
  const low = free / total < 0.1
  return (
    <>
    <section class="pn c">
      <div class="r"><h2>Drive</h2>{low && <Chip kind="wa">Nearly full</Chip>}<span class="sp" /><span class="mut">{bytes(total - free)} used of {bytes(total)}</span></div>
      <Segments height={48} legend="big" parts={[
        { name: 'Models', size: models, text: bytes(models), color: 'var(--s1)' },
        { name: 'halOS, engines and everything else', size: total - free - models, text: bytes(Math.max(0, total - free - models)), color: 'var(--s2)' },
        { name: 'Free', size: free, text: bytes(free) },
      ]} />
      <p class="mut">{low ? 'Delete a model you no longer use to make room.' : 'Models take most of the room. You can delete the ones you no longer use.'}</p>
      <a class="b" href="#/models/installed">See models on this machine</a>
    </section>
    {data.drives.map((d) => (
      <section key={d.id} class="pn c">
        <div class="r"><h2>{d.name || 'Drive'}</h2>{d.problem ? <Chip kind="wa">Needs attention</Chip> : <Chip kind="ok">Healthy</Chip>}</div>
        {d.problem && <p>{d.problem}</p>}
        <dl class="rows">
          {([
            ['Life used', d.worn + '%'],
            ['Temperature', d.temp_c + ' °C'],
            ['Switched on', plain(d.hours, 'hour')],
            ...(d.lost ? [['Lost data', num(d.lost) + (d.lost === 1 ? ' time' : ' times')]] : []),
          ]).map(([k, v]) => <div key={k} class="r"><dt class="mut" style={{ width: '130px' }}>{k}</dt><dd class="fill">{v}</dd></div>)}
        </dl>
      </section>
    ))}
    </>
  )
}
