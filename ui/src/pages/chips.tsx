// Settings, GPU and NPU: whether the whole machine can use the NPU. The choice is the IOMMU's.
import { useState } from 'preact/hooks'
import { post, put, type Iommu, type System, type Updates } from '../api'
import { say, set, useGet } from '../store'
import { Btn, Dialog, Form, Wait } from '../ui'
import { WhenFields, day, seconds } from './updates'

export function ChipsPanel() {
  const iommu = useGet<Iommu>('/iommu', '', 10000)
  const system = useGet<System>('/system')
  const [turn, setTurn] = useState<'off' | 'on' | null>(null)
  const io = iommu.data
  if (!io) return <Wait error={iommu.error} />
  const waits = io.off !== io.off_next
  // While it is off by choice, the pressed card says so already.
  const why = io.off ? null : system.data?.npu.why
  return (
    <section class="pn c">
      <div><h2>GPU and NPU</h2><p class="mut" style={{ marginTop: '4px' }}>For the whole machine, whichever engine runs. Changing it restarts the machine.</p></div>
      <div class="g2" role="group" aria-label="What the machine can use">
        <button type="button" class="pick" aria-pressed={!io.off} onClick={() => { if (io.off) setTurn('on') }}><h2>GPU and NPU</h2><span class="mut sm">Engines run on the GPU, and small helper models can run on the NPU. Right for most people.</span></button>
        {(io.can_change || io.off) && <button type="button" class="pick" aria-pressed={io.off} onClick={() => { if (!io.off) setTurn('off') }}><h2>GPU only, IOMMU off</h2><span class="mut sm">Long prompts are read faster. The NPU can’t be used, and the machine is less protected.</span></button>}
      </div>
      {why && <p class="note wa">{why}</p>}
      {!io.can_change && !io.off && <p class="mut sm">The IOMMU can be turned off only on an installed halOS with an AMD processor.</p>}
      {waits && <section class="note wa c"><p><b>The IOMMU is turned {io.off_next ? 'off' : 'on'} at the next restart of the machine.</b> {io.restart_at && `It restarts ${day(io.restart_at)}.`}</p>
        <div class="r"><button type="button" class="b" onClick={() => setTurn(io.off_next ? 'off' : 'on')}>{io.restart_at ? 'Change when' : 'Restart'}</button>
          <Btn run={async () => { await put('/iommu', { off: io.off }); iommu.reload(); say('The IOMMU stays ' + (io.off ? 'off' : 'on')) }}>Don’t change it</Btn></div></section>}
      {turn && <TurnIommu off={turn === 'off'} close={() => setTurn(null)} done={iommu.reload} />}
    </section>
  )
}

function TurnIommu({ off, close, done }: { off: boolean; close: () => void; done: () => void }) {
  const [at, setAt] = useState<string | null>(null)
  const { data } = useGet<Updates>('/updates')
  const halos = data?.items.find((u) => u.id === 'halos')
  const run = async () => {
    await put('/iommu', { off, ...(at !== null && { at: seconds(at) }) })
    if (at === null) {
      await post('/system/power', { action: 'restart' })
      return set({ power: 'restart' })
    }
    close()
    done()
    say('The machine restarts at the time you chose')
  }
  return (
    <Dialog title={off ? 'Turn the IOMMU off?' : 'Turn the IOMMU on?'} close={close}>
      {off ? <>
        <p>The IOMMU is a part of the processor that keeps devices from reading memory that isn’t theirs. It costs the GPU some speed.</p>
        <ul class="c tight" style={{ margin: 0, paddingLeft: '20px' }}>
          <li><b>Gain:</b> prompts are read about 15% faster, as Halogen’s makers measured on one machine. Replies aren’t written faster. Nobody has measured the other engines.</li>
          <li><b>No NPU:</b> models on the NPU are turned off. They stay on the drive.</li>
          <li><b>Less protection:</b> a device plugged into a USB4 port can read all of the machine’s memory. Choose this only where nobody you don’t trust can touch the machine.</li>
        </ul>
      </> : <p>The NPU can be used again, and devices are kept out of memory that isn’t theirs. Prompts are read a little slower. After the restart, you can turn the NPU models on again under Engines.</p>}
      {halos?.previous && <p class="note wa">Afterwards you can’t go back to halOS {halos.previous} any more, until the next update. Its place on the drive is needed for this change.</p>}
      {halos?.downloaded && <p class="note">halOS {halos.downloaded} is downloaded, so this restart also installs it.</p>}
      <Form ok={at === null ? 'Restart the machine' : 'Restart later'} busy="Saving" danger={off} run={run} onCancel={close}>
        <WhenFields now="Restart the machine now" at={at} set={setAt} />
        <p class="mut sm">Chat and connected apps stop while it restarts, and the model loads again. You can change this back at any time.</p>
      </Form>
    </Dialog>
  )
}
