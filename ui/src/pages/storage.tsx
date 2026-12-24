import { useState } from 'preact/hooks'
import { post, type Drives, type System } from '../api'
import { bytes } from '../format'
import { useGet } from '../store'
import { num, plain } from '../format'
import { Chip, Dialog, Field, Form, Segments, Wait } from '../ui'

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
    <MoreDrives />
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

const HOLDS = { nothing: 'It is empty.', data: 'It has data on it.', halos: 'It has halOS on it.', models: 'It has halOS models on it.' }

/** Drives for more models, and the ones that could become one. */
function MoreDrives() {
  const { data, error, reload } = useGet<Drives>('/system/drives', '', 30000)
  const [adding, setAdding] = useState<Drives['spare'][number] | null>(null)
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <>
      {data.drives.map((d) => (
        <section key={d.id} class="pn c">
          <div class="r"><h2>{d.name || 'Second drive'}</h2><Chip>For models</Chip><span class="sp" /><span class="mut">{bytes(d.total - d.free)} used of {bytes(d.total)}</span></div>
          <Segments height={24} parts={[
            { name: 'Models', size: d.models, text: bytes(d.models), color: 'var(--s1)' },
            { name: 'Free', size: d.free, text: bytes(d.free) },
          ]} />
        </section>
      ))}
      {data.spare.map((d) => (
        <section key={d.name} class="pn c">
          <div class="r"><h2>{d.model}</h2><Chip>Not used</Chip><span class="sp" /><span class="mut">{bytes(d.bytes)}</span></div>
          <p class="mut">{HOLDS[d.has]} halOS can use it for more models. That erases it.</p>
          <button type="button" class="b" onClick={() => setAdding(d)}>Use for models</button>
        </section>
      ))}
      {adding && <Add drive={adding} close={() => setAdding(null)} added={reload} />}
    </>
  )
}

function Add({ drive, close, added }: { drive: Drives['spare'][number]; close: () => void; added: () => void }) {
  const [sure, setSure] = useState(false)
  const [password, setPassword] = useState('')
  const run = async () => {
    await post('/system/drives', { disk: drive.name, password })
    added()
    close()
  }
  return (
    <Dialog title="Use this drive for models" close={close}>
      <Form ok="Erase and use" busy="Preparing the drive" danger disabled={!sure || !password} run={run} onCancel={close}>
        <p>New models go to the drive with the most room. If this drive is taken out or fails, only the models on it are gone.</p>
        <label class="radio"><input type="checkbox" checked={sure} onChange={(e) => setSure(e.currentTarget.checked)} /><span class="fill">Erase everything on {drive.model}, {bytes(drive.bytes)} ({drive.name}). {HOLDS[drive.has]} This can’t be undone.</span></label>
        <Field label="Your password" type="password" auto="current-password" required value={password} set={setPassword} />
      </Form>
    </Dialog>
  )
}
