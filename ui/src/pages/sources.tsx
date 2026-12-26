// Where models are downloaded from, and the VPN for the sites other than Hugging Face.
import { useState } from 'preact/hooks'
import { put } from '../api'
import { ask, say, useGet } from '../store'
import { Btn, Chip, Wait } from '../ui'

interface From { from: 'huggingface' | 'pirateface' | 'openface'; vpn: string | null }

export function Sources() {
  const { data, error, reload } = useGet<From>('/models/from')
  const [bad, setBad] = useState('')
  if (!data) return <Wait error={error} retry={reload} />
  const change = async (body: { from?: string; vpn?: string }, done: string) => {
    setBad('')
    try { await put('/models/from', body); say(done); reload() } catch (x) { setBad((x as Error).message) }
  }
  const other = data.from !== 'huggingface'
  return (
    <section class="pn c">
      <h2>Download from</h2>
      <select class="in" aria-label="Download models from" value={data.from} onChange={(e) => change({ from: e.currentTarget.value }, 'Saved')}>
        <option value="huggingface">Hugging Face (usual)</option>
        <option value="pirateface">Pirate Face (torrents)</option>
        <option value="openface">OpenFace (torrents)</option>
      </select>
      {other && <>
        <p class="mut">Only models with an open licence that are still public. Neither site says who runs it, so halOS keeps a file only if it is exactly the expected one. Searching still uses Hugging Face.</p>
        <p class="note wa">With torrents, others who share the same model can see your internet address. halOS sends them next to nothing and stops once the model is here. A VPN hides your address.</p>
        <h3>VPN (recommended)</h3>
        {data.vpn ? <div class="r"><Chip kind="ok">VPN set up</Chip><span class="mut sm">{data.vpn}</span><span class="sp" />
          <button type="button" class="b d" onClick={() => ask({ title: 'Remove the VPN?', text: 'Downloads from torrents will show your own internet address.', ok: 'Remove', danger: true, run: async () => { await put('/models/from', { vpn: '' }); say('VPN removed'); reload() } })}>Remove</button></div>
          : <label class="f">WireGuard file from your VPN provider
            <input class="in" type="file" accept=".conf,text/plain" onChange={async (e) => { const f = e.currentTarget.files?.[0]; e.currentTarget.value = ''; if (f) await change({ vpn: await f.slice(0, 20000).text() }, 'VPN saved') }} /></label>}
        <p class="mut sm">Only these downloads use the VPN, and they stop if it drops. This page, your apps and linked machines are not affected.</p>
      </>}
      {bad && <p class="err" role="alert">{bad}</p>}
      {!other && data.vpn && <Btn kind="link" run={() => change({ vpn: '' }, 'VPN removed')}>Remove the saved VPN</Btn>}
    </section>
  )
}
