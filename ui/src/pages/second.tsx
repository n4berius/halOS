// A second model that stays loaded beside the first, so apps use either by name without a switch.
import { useState } from 'preact/hooks'
import { put, type Second } from '../api'
import { explain, say, useGet } from '../store'
import { Chip, Toggle } from '../ui'

const WHAT = { 'Read aloud': 'reads aloud', Transcription: 'writes down speech', Music: 'makes music', 'Sound effects': 'makes sound effects', '3D models': '' } as const

const STATE = { off: null, waiting: ['Waiting', ''], starting: ['Loading', 'in2'], running: ['Running', 'ok'], no_room: ['No room', 'wa'], failed: ['Not running', 'wa'] } as const

/** The page under Chat that a sound model is used from. */
const PageOf = ({ makes }: { makes: string }) => makes === 'Music' || makes === 'Sound effects'
  ? <a href="#/chat/sounds">Chat, Music &amp; sounds</a> : <a href="#/chat/speech">Chat, Speech</a>

export function SecondModel() {
  const { data, reload } = useGet<Second>('/second', '', 3000)
  // Switched on, with no model chosen yet.
  const [asked, setAsked] = useState(false)
  if (!data) return null
  const { chosen, memory, choices } = data
  const send = (body: unknown) => put('/second', body).then(() => { say('Saved'); reload() }, (e) => { say(explain(e), true); reload() })
  const now = choices.find((c) => c.engine === chosen?.engine && c.model === chosen?.model)
  const on = !!chosen || asked
  const state = chosen ? STATE[data.state] : null
  const free = memory ? Math.max(0, memory.total - memory.first - memory.second) : 0
  const parts = memory ? [['First model', memory.first, 'var(--ac)'], ['Second model', memory.second, 'var(--ok)']] as const : []
  const pick = (value: string) => {
    const c = choices.find((x) => x.engine + '/' + x.model === value)
    if (c) send({ engine: c.engine, model: c.model, context: c.contexts[0] })
  }
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h3>Second model</h3>{state && <Chip kind={state[1]}>{state[0]}</Chip>}</div>
          <p class="mut" style={{ marginTop: '4px' }}>Stays loaded beside your chat model, with no waiting: another chat model, or one that speaks, listens or makes music and sounds. The first model comes first: halOS stops the second one if the first needs the room.</p>
        </div>
        <Toggle label="Second model" on={on} set={(want) => { setAsked(want); if (!want && chosen) send({ model: null }) }} />
      </div>
      {on && !choices.length && <p class="mut">No model can be used yet. <a href="#/models/get">Get a model</a> and install its engine.</p>}
      {on && choices.length > 0 && (
        <div class="r">
          <label class="f grow"><span>Model</span>
            <select class="in" value={chosen ? chosen.engine + '/' + chosen.model : ''} onChange={(e) => pick(e.currentTarget.value)}>
              {!chosen && <option value="">Choose a model</option>}
              {([['Chat', false], ['Voice and sound', true]] as const).map(([group, sound]) => (
                <optgroup key={group} label={group}>
                  {choices.filter((c) => !!c.makes === sound).map((c) => <option key={c.engine + '/' + c.model} value={c.engine + '/' + c.model} disabled={!c.fits}>{c.name}{c.makes ? ', ' + WHAT[c.makes] : ' on ' + c.engine_name}{c.fits ? '' : ' (no room)'}</option>)}
                </optgroup>
              ))}
            </select>
          </label>
          {chosen && now && now.contexts.length > 0 && (
            <label class="f grow"><span>Longest conversation</span>
              <select class="in" value={chosen.context ?? ''} onChange={(e) => send({ engine: chosen.engine, model: chosen.model, context: Number(e.currentTarget.value) })}>
                {now.contexts.map((c) => <option key={c} value={c}>{c / 1024}k tokens (about {Math.round(c * 0.75 / 500 / 10) * 10} pages)</option>)}
              </select>
            </label>
          )}
        </div>
      )}
      {chosen && data.why && <p class={data.state === 'failed' || data.state === 'no_room' ? 'err sm' : 'mut sm'}>{data.why}</p>}
      {memory && (
        <>
          <div style={{ display: 'flex', height: '14px', borderRadius: '7px', overflow: 'hidden', background: 'rgba(127,127,127,.2)' }} role="img" aria-label={`Of ${memory.total} GB of memory: first model ${memory.first} GB, second model ${memory.second} GB`}>
            {parts.map(([name, gib, color]) => <div key={name} style={{ width: Math.min(100, (gib / memory.total) * 100) + '%', background: color, borderRight: '2px solid var(--bg)' }} />)}
          </div>
          <div class="r sm">
            {parts.map(([name, gib, color]) => <span key={name}><span style={{ display: 'inline-block', width: '10px', height: '10px', borderRadius: '3px', background: color, marginRight: '6px' }} />{name} about {gib} GB</span>)}
            <span class="mut">{free} GB left for the rest</span>
          </div>
        </>
      )}
      {data.state === 'running' && now?.makes && <p class="mut sm"><PageOf makes={now.makes} /> uses it now. Apps ask for <span class="mono">{data.call}</span>. Chat still goes to the first model.</p>}
      {data.state === 'running' && data.call && !now?.makes && <p class="mut sm">Apps call it <span class="mono">{data.call}</span>. Everything else still goes to the first model.</p>}
    </section>
  )
}
