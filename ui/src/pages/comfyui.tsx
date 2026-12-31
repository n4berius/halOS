// ComfyUI: downloading it, starting it and seeing to its custom nodes. Its own screen is its own
// page, on a port of its own behind halOS's sign-in (see crates/halosd/src/addons/comfyui.rs).
import { useState } from 'preact/hooks'
import { del, post, put, type Comfy } from '../api'
import { Installing, uninstall } from '../engine'
import { ago } from '../format'
import { ask, refresh, useGet, useStore } from '../store'
import { Btn, Chip, Toggle, Wait } from '../ui'

const Warning = () => <p class="note wa">Custom nodes are programs written by strangers. A bad one can take or change your ComfyUI files, use your network and misuse this machine. Only add ones you trust.</p>

export function ComfyUI() {
  const { overview } = useStore()
  const image = overview?.jobs.filter((j) => j.engine === 'comfyui').map((j) => j.state).join()
  const { data: c, error, reload } = useGet<Comfy>('/comfyui', image, 3000)
  const [agreed, setAgreed] = useState(false)
  if (!c) return <Wait error={error} retry={reload} />
  const call = async (run: () => Promise<unknown>) => { await run(); await refresh(); reload() }
  const start = (safe: boolean) => call(() => post('/comfyui/start', { safe }))
  const remove = c.installed && <p><button type="button" class="b d" onClick={() => uninstall('comfyui', 'ComfyUI', reload)}>Uninstall ComfyUI</button></p>
  const address = `${location.protocol}//${location.hostname}:${c.port}/`
  if (!c.offered) return <p class="mut lead">This halOS has no ComfyUI yet. It comes with an update.</p>
  if (!c.installed || c.installing) return (
    <>
      <section class="pn c">
        <div class="r"><h2>{c.installed ? 'Getting the new ComfyUI' : 'Set up ComfyUI'}</h2><Chip kind="wa">Experimental</Chip></div>
        <p>Build your own steps for making pictures, video and sound, or load a workflow you already have. ComfyUI has its own screen, which opens in a new tab.</p>
        <p class="mut sm">It runs in its own box, apart from halOS’s passwords and your chats. Only admins can open it. It downloads about 3 GB and takes about 9 GB on the drive, plus the models you add.</p>
        <Warning />
        <Installing id="comfyui" name="ComfyUI" installing={c.installing} error={c.install_error} />
        {!c.installing && <>
          <label class="r nw"><input type="checkbox" checked={agreed} onChange={(e) => setAgreed(e.currentTarget.checked)} /><span class="grow">I understand what custom nodes can do</span></label>
          <div class="r"><Btn kind="p" busy="Starting the download" disabled={!agreed} run={() => call(async () => { await post('/comfyui/install', { agreed }) })}>Download ComfyUI</Btn></div>
        </>}
      </section>
      {remove}
    </>
  )
  const off = c.state === 'off'
  return (
    <>
      <section class="pn c">
        <div class="r"><h2>ComfyUI {c.version}</h2><Chip kind="wa">Experimental</Chip></div>
        <p class="mut sm" role="status">{off ? 'Stopped. It takes no memory.' : c.state === 'starting' ? 'Starting. This can take a few minutes the first time.'
          : c.safe ? 'Running without custom nodes.' : c.paused ? 'Running with all the memory. Chat waits until you stop ComfyUI.' : 'Running. It shares graphics memory with your chat model.'}</p>
        <div class="r">
          {c.state === 'ready' && <a class="b p" href={address} target="_blank" rel="noopener">Open ComfyUI</a>}
          {off ? <Btn kind="p" busy="Starting" run={() => start(false)}>Start</Btn> : <Btn busy="Stopping" run={() => call(() => post('/comfyui/stop'))}>Stop</Btn>}
        </div>
        <div class="r nw">
          <div class="grow"><b>Stop the chat model while ComfyUI runs</b><p class="mut sm">Gives ComfyUI all the memory, mainly for video. Chat waits meanwhile. Counts from the next start.</p></div>
          <Toggle label="Stop the chat model while ComfyUI runs" on={c.free_memory} set={(free_memory) => call(() => put('/comfyui', { free_memory }))} />
        </div>
        <p class="mut sm">What you make is also kept under <a href="#/chat/artifacts">Artifacts</a>.</p>
      </section>
      <section class="pn c">
        <h2>Custom nodes</h2>
        <Warning />
        <p class="mut sm">Add them inside ComfyUI, in its Manager. They show up here.</p>
        {c.nodes.length === 0 ? <p class="mut">None yet.</p> : <div class="rows">{c.nodes.map((n) => (
          <div key={n.name} class="r nw">
            <div class="grow" style={{ minWidth: 0, overflowWrap: 'anywhere' }}><b>{n.name}</b><p class="mut sm">Changed {ago(n.added)}</p></div>
            <button type="button" class="b d" aria-label={'Remove ' + n.name} disabled={!off} onClick={() => ask({ title: 'Remove ' + n.name + '?', text: 'Workflows that use it stop working until you add it again.', ok: 'Remove', danger: true, run: () => call(() => del('/comfyui/nodes/' + encodeURIComponent(n.name))) })}>Remove</button>
          </div>
        ))}</div>}
        {!off && c.nodes.length > 0 && <p class="mut sm">Stop ComfyUI to remove one.</p>}
        {off && c.nodes.length > 0 && <div class="r"><span class="grow">Something broken? Start once without any custom nodes.</span><Btn busy="Starting" run={() => start(true)}>Start without them</Btn></div>}
      </section>
      {remove}
    </>
  )
}
