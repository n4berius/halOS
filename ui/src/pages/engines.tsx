// The engines, grouped by what they make. The names of the groups are those of Models, On this machine.
import type { SoundEngine } from '../api'
import { Progress, StartStop } from '../engine'
import { useStore } from '../store'
import { Chip, EngineChip, Wait } from '../ui'

const SOUND: Record<SoundEngine['state'], [string, '' | 'ok' | 'in2']> = {
  no_model: ['No model yet', ''], downloading: ['Downloading', 'in2'], ready: ['Ready', 'ok'], busy: ['Making a sound', 'ok'],
}

// The engine's own project, for problems that are not halOS's.
const Issues = ({ name, url }: { name: string; url: string }) => url ? <> · <a href={url} target="_blank" rel="noreferrer">{name} issues</a></> : null

export function Engines() {
  const { overview } = useStore()
  if (!overview) return <Wait />
  const sound = overview.sound_engine
  const [state, kind] = SOUND[sound.state]
  const models = overview.audio.map((m) => m.name).join(', ')
  return (
    <>
      <p class="mut lead">An engine is the program that runs a model. halOS keeps it apart from the rest of the system, so it can be updated or restarted safely.</p>
      <div class="sh"><h2>Chat</h2><p class="mut">One runs at a time. Using a model switches to its engine.</p></div>
      {[...overview.engines].sort((a, b) => Number(a.experimental) - Number(b.experimental)).map((e) => (
        <section key={e.id} class="pn c">
          <div class="r">
            <div class="grow">
              <div class="r"><h3>{e.name}</h3>{e.id === 'halogen' && <Chip kind="in2">Recommended</Chip>}{e.experimental && <Chip kind="wa">Experimental</Chip>}<EngineChip e={e} /></div>
              <p class="mut" style={{ marginTop: '4px' }}>{e.description}</p>
              <p class="mut sm" style={{ marginTop: '6px' }}>{e.model ? 'Model: ' + e.model.name + '. ' : ''}Version {e.version}<Issues name={e.name} url={e.issues_url} /></p>
            </div>
            <StartStop e={e} />
            <a class={'b' + (e.state === 'not_set_up' ? '' : ' p')} href={'#/engines/' + e.id}>Settings</a>
          </div>
          <Progress e={e} />
        </section>
      ))}
      <div class="sh"><h2>Music and sound effects</h2><p class="mut">Runs beside your chat model and never takes its place.</p></div>
      <section class="pn c">
        <div class="r">
          <div class="grow">
            <div class="r"><h3>{sound.name}</h3><Chip kind={kind}>{state}</Chip></div>
            <p class="mut" style={{ marginTop: '4px' }}>Songs and sound effects from a description. It starts by itself when one is asked for.</p>
            <p class="mut sm" style={{ marginTop: '6px' }}>{models ? (overview.audio.length > 1 ? 'Models: ' : 'Model: ') + models + '. ' : ''}Version {sound.version}<Issues name={sound.name} url={sound.issues_url} /></p>
          </div>
          <a class={'b' + (sound.state === 'no_model' ? ' p' : '')} href={sound.state === 'downloading' ? '#/models/downloads' : '#/chat/sounds'}>
            {sound.state === 'no_model' ? 'Choose a model' : sound.state === 'downloading' ? 'See the download' : 'Make music or sounds'}
          </a>
        </div>
      </section>
    </>
  )
}
