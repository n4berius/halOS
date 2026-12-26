// The self-test of the machine: one button, what works in plain words, and a text to send along.
import { useState } from 'preact/hooks'
import { post, type SelfTest, type SelfTestReport } from '../api'
import { ago, plain } from '../format'
import { useGet } from '../store'
import { Bar, Btn, Chip, Copy, Wait } from '../ui'

const WORDS = { works: 'Works', problem: 'Problem', skipped: 'Not checked' } as const
const KIND = { works: 'ok', problem: 'er', skipped: '' } as const
// What matters most comes first.
const ORDER = { problem: 0, works: 1, skipped: 2 } as const

/** The report as text, for a message or an issue. halOS puts no names, addresses or keys in it. */
const asText = (r: SelfTestReport) => [
  'halOS self-test, ' + new Date(r.at * 1000).toISOString().slice(0, 16).replace('T', ' ') + ' UTC',
  'halOS ' + r.version + ' on ' + r.machine,
  ...(r.engine ? [r.engine] : []),
  ...(r.finished ? [] : ['The test was cut off before it finished.']),
  '',
  ...r.checks.flatMap((c) => [`${WORDS[c.result].toUpperCase()}: ${c.title}. ${c.text}`, ...(c.log ?? []).map((l) => '    ' + l)]),
].join('\n')

export function SelfTestPanel() {
  const { data, error, reload } = useGet<SelfTest>('/self-test', '', 1500)
  const [sleep, setSleep] = useState(true)
  const [sound, setSound] = useState(true)
  const [engines, setEngines] = useState(true)
  if (!data) return <Wait error={error} retry={reload} />
  const { step, report: r } = data
  const found = (result: string) => r?.checks.filter((c) => c.result === result).length ?? 0
  const extra = data.other_engines.length > 0 || data.pictures
  const tried = [...data.other_engines, ...(data.pictures ? ['pictures'] : [])].join(', ')
  const share = 'share' in navigator ? () => navigator.share({ text: asText(r!) }).catch(() => {}) : null
  return (
    <>
      <section class="pn c">
        <h2>Self-test</h2>
        <p class="mut lead">Tries the model, power readings, drives, sleep and sound on this machine, and says what works. It erases nothing and downloads nothing, and puts everything back as it was.</p>
        {!step && <>
          {data.can_sleep && <label class="radio"><input type="checkbox" checked={sleep} onChange={(e) => setSleep(e.currentTarget.checked)} /><span><b>Test sleep and wake.</b> Chat and apps wait while the model starts again, which can take a few minutes.</span></label>}
          {data.swap_for_sound && <label class="radio"><input type="checkbox" checked={sound} onChange={(e) => setSound(e.currentTarget.checked)} /><span><b>Test sound with {data.swap_for_sound}.</b> It takes the place of your model for a few minutes, so chat and apps don’t work meanwhile.</span></label>}
          {extra && <label class="radio"><input type="checkbox" checked={engines} onChange={(e) => setEngines(e.currentTarget.checked)} /><span><b>Try {tried} too.</b> Each one starts with a small model you have, one after another. Chat and apps don’t work meanwhile, which can take a while.</span></label>}
          <div class="r"><Btn kind="p" busy="Starting" run={async () => { await post('/self-test', { sleep: data.can_sleep && sleep, sound: !!data.swap_for_sound && sound, engines: extra && engines }); reload() }}>{r ? 'Test again' : 'Start the self-test'}</Btn></div>
        </>}
        {step && <div class="c tight" role="status"><b>{step}</b><Bar part={null} label="Self-test" /><p class="mut sm">This takes a few minutes. You can close this page: the test goes on, and the result waits here.</p></div>}
      </section>
      {r && r.checks.length > 0 && <section class="pn c">
        <div class="r"><h2>{step ? 'So far' : found('problem') ? plain(found('problem'), 'problem') + ' found' : r.finished ? 'Everything it checked works' : 'The test was cut off'}</h2><span class="sp" />{!step && <span class="mut sm">{ago(r.at)}</span>}</div>
        <div class="rows">{[...r.checks].sort((a, b) => ORDER[a.result] - ORDER[b.result]).map((c, i) => (
          <div key={i} class="c tight">
            <div class="r nw"><b class="fill">{c.title}</b><Chip kind={KIND[c.result]}>{WORDS[c.result]}</Chip></div>
            <p class="mut sm">{c.text}</p>
            {c.log && <pre tabIndex={0} style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', maxHeight: '240px' }}>{c.log.join('\n')}</pre>}
          </div>
        ))}</div>
        {!step && <>
          <div class="r"><Copy text={asText(r)} label="Copy the result" />{share && <button type="button" class="b" onClick={share}>Share</button>}</div>
          <p class="mut sm">The copy includes what an engine said when it failed, with keys, names and addresses taken out. Look through it before you send it.</p>
        </>}
      </section>}
    </>
  )
}
