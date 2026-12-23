import type { System } from '../api'
import { bytes } from '../format'
import { useGet } from '../store'
import { Chip, Segments, Wait } from '../ui'

export function Storage() {
  const { data, error, reload } = useGet<System>('/system', '', 30000)
  if (!data) return <Wait error={error} retry={reload} />
  const { total, free, models } = data.disk
  const low = free / total < 0.1
  return (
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
  )
}
