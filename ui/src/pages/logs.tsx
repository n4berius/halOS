import { useEffect, useRef, useState } from 'preact/hooks'
import { del } from '../api'
import { ask, say, useGet } from '../store'
import { Copy, Toggle } from '../ui'

interface Logs { sources: { id: string; name: string }[]; size: string | null; text: string }

export function LogsPanel() {
  const [source, setSource] = useState('halos')
  const [debug, setDebug] = useState(false)
  const log = useGet<Logs>(`/logs?source=${source}&debug=${debug ? 1 : 0}`, '', 5000)
  // What is on screen may still be the last choice's answer while the next one is read.
  const [sources, setSources] = useState<Logs['sources']>([])
  useEffect(() => { if (log.data) setSources(log.data.sources) }, [log.data])
  const box = useRef<HTMLPreElement>(null)
  const follow = useRef(true)
  useEffect(() => { follow.current = true }, [source, debug])
  useEffect(() => { const b = box.current; if (b && follow.current) b.scrollTop = b.scrollHeight }, [log.data?.text])
  const clear = () => ask({
    title: 'Clear all logs?',
    text: 'Every log on this page and on the engine pages is deleted for good. If something went wrong and you may want to report it, download the report first.',
    ok: 'Clear logs',
    danger: true,
    run: async () => { await del('/logs'); say('Logs cleared'); log.reload() },
  })
  return (
    <>
      <section class="pn c">
        <div class="r">
          <div class="grow"><h2>Logs</h2><p class="mut sm">What this machine wrote down, newest at the bottom. Only admins see this.</p></div>
          {log.data?.text && <Copy text={log.data.text} />}
        </div>
        <div class="r">
          <select class="in grow" aria-label="Which log" value={source} onChange={(e) => setSource(e.currentTarget.value)}>
            {(sources.length ? sources : [{ id: 'halos', name: 'halOS' }]).map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
          <div class="r nw"><span>Debug</span><Toggle on={debug} set={setDebug} label="Debug: show every line" /></div>
        </div>
        <p class="mut sm">{debug ? 'Showing every line.' : 'Showing warnings and errors. Turn on Debug to see every line.'}</p>
        {log.data ? log.data.text
          ? <pre ref={box} class="log" tabIndex={0} onScroll={(e) => { const b = e.currentTarget; follow.current = b.scrollHeight - b.scrollTop - b.clientHeight < 40 }}>{log.data.text}</pre>
          : <p class="mut">{debug ? 'This log is empty.' : 'No warnings or errors here.'}</p>
          : <p class={log.error ? 'err' : 'mut'}>{log.error || 'Loading'}</p>}
      </section>
      <section class="pn c">
        <div class="r">
          <div class="grow"><h2>Space and clearing</h2><p class="mut sm lead">{log.data?.size && <>Logs take up {log.data.size}. </>}halOS keeps at most 1 GB and 30 days, and the oldest go first.</p></div>
          <button type="button" class="b d" onClick={clear}>Clear logs</button>
        </div>
      </section>
      <section class="pn c">
        <div class="r">
          <div class="grow"><h2>Report for an issue</h2><p class="mut sm lead">One file with all of these logs. halOS takes out keys, passwords, addresses and names. What people typed can still be in it, so read it before you post it anywhere public.</p></div>
          <a class="b" href="/api/logs/report" download="halos-report.txt">Download report</a>
        </div>
      </section>
    </>
  )
}
