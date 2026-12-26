// The machine at work, beside the sign-in form, and who gets to see it.
import { useEffect, useRef, useState } from 'preact/hooks'
import { api, get, type Glance, type GlanceShow } from '../api'
import { startCore, type Pulse } from '../core'
import { say, useGet } from '../store'
import { Wait } from '../ui'

export function useGlance(ask: boolean): Glance | null {
  const [glance, setGlance] = useState<Glance | null>(null)
  useEffect(() => {
    if (!ask) return
    let live = true
    let timer = 0
    const read = async () => {
      // A tab nobody looks at asks for nothing.
      if (!document.hidden) {
        try {
          const g = await get<Glance>('/glance')
          if (live) setGlance(g)
        } catch { if (live) setGlance(null) }
      }
      if (live) timer = window.setTimeout(read, 2000)
    }
    read()
    return () => { live = false; clearTimeout(timer) }
  }, [ask])
  return glance
}

const SAYS = { ready: 'ready', loading: 'loading', asleep: 'asleep', off: '' }

export function Core({ host, glance }: { host: string; glance: Glance | null }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const [tps, setTps] = useState(0)
  const g = glance?.shown ? glance : null
  const pulse = useRef<Pulse>({ name: 'halOS', state: 'unknown', size: null, tps: 0, running: 0, waiting: 0 })
  pulse.current = !g ? { name: 'halOS', state: 'unknown', size: null, tps: 0, running: 0, waiting: 0 }
    : { name: g.model ?? 'halOS', state: g.state, size: g.size, tps: g.tps ?? 0, running: g.running ?? 0, waiting: g.waiting ?? 0 }
  useEffect(() => startCore(canvas.current!, () => pulse.current, setTps), [])
  const number = (n: number | null | undefined) => n ?? '–'
  return (
    <aside class="live" aria-label="This machine">
      <p class="host">{host}</p>
      {g && <p class="model"><i />{g.model ? <><b>{g.model}</b><span>· {g.state === 'ready' && g.running ? 'answering' : SAYS[g.state]}</span></> : <b>No model is running</b>}</p>}
      <canvas ref={canvas} aria-hidden="true" />
      {g && <dl>
        <div><dt>tokens / s</dt><dd>{g.tps === null ? '–' : tps}</dd></div>
        <div><dt>in progress</dt><dd>{number(g.running)}</dd></div>
        <div><dt>waiting</dt><dd>{number(g.waiting)}</dd></div>
      </dl>}
    </aside>
  )
}

const CHOICES: [GlanceShow['show'], string, string][] = [
  ['local', 'Visitors on my network', 'People who reach halOS from the internet see only its name.'],
  ['everyone', 'Everyone who can open the page', 'Also from the internet, without signing in.'],
  ['nobody', 'Nobody', 'The page shows the machine’s name and no more.'],
]

export function GlancePanel() {
  const { data, error, reload } = useGet<GlanceShow>('/glance/show')
  if (!data) return <Wait error={error} retry={reload} />
  const choose = async (show: GlanceShow['show']) => {
    try {
      await api('PUT', '/glance/show', { show })
      say('Saved')
    } catch (e) { say((e as Error).message, true) }
    reload()
  }
  return (
    <section class="pn c">
      <h2>Sign-in page</h2>
      <p class="mut">It can show the running model, its speed and how many requests there are, before anyone signs in. Never who asks, or what.</p>
      <div class="c tight" role="radiogroup" aria-label="Who sees the activity on the sign-in page">
        {CHOICES.map(([id, name, what]) => (
          <label key={id} class="radio"><input type="radio" name="glance" checked={data.show === id} onChange={() => choose(id)} /><span>{name}<span class="mut sm" style={{ display: 'block' }}>{what}</span></span></label>
        ))}
      </div>
    </section>
  )
}
