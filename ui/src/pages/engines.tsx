// The engines, grouped by what they make. The names of the groups are those of Models, Installed.
import { useState } from 'preact/hooks'
import { post, type SoundEngine, type Update, type Updates } from '../api'
import { Progress, StartStop } from '../engine'
import { Egg } from '../egg'
import { web } from '../format'
import { say, useGet, useStore } from '../store'
import { Btn, Chip, EngineChip, Wait } from '../ui'
import { SwitchModels } from './switching'
import { Install, Versions, day } from './updates'

const SOUND: Record<SoundEngine['state'], [string, '' | 'ok' | 'in2']> = {
  no_model: ['No model yet', ''], downloading: ['Downloading', 'in2'], ready: ['Ready', 'ok'], busy: ['Making a sound', 'ok'],
}

// The engine's own project, for problems that are not halOS's.
const Issues = ({ name, url }: { name: string; url: string }) => url ? <> · <a href={url} target="_blank" rel="noreferrer">{name} issues</a></> : null

// What is newer for one engine. The same dialog as on its Version tab asks when to restart.
function Newer({ u, checked, open, choose }: { u: Update; checked: boolean; open: () => void; choose: () => void }) {
  const next = u.available ?? u.downloaded
  return (
    <div class="r sm">
      {next ? <Chip kind="in2">{next + (u.available ? ' is out' : ' is ready')}</Chip> : checked ? <Chip kind="ok">Up to date</Chip> : <Chip>Not checked yet</Chip>}
      {u.restart_at && <span>Restarts into it {day(u.restart_at)}.</span>}
      {u.busy ? <span class="mut"><span class="spin" /> {u.message}</span> : u.message && <span class="err">{u.message}</span>}
      {next && web(u.notes_url) && <a href={web(u.notes_url)} target="_blank" rel="noreferrer">What’s new</a>}
      {next && !u.busy && <button type="button" class="b p" aria-label={'Update ' + u.name} onClick={open}>{u.restart_at ? 'Change' : 'Update'}</button>}
      {!u.busy && <button type="button" class="b" aria-label={'Choose a version of ' + u.name} onClick={choose}>Choose version</button>}
    </div>
  )
}

export function Engines() {
  const { overview } = useStore()
  const { data: updates, reload } = useGet<Updates>('/updates', '', 3000)
  const [open, setOpen] = useState<Update | null>(null)
  const [pick, setPick] = useState<Update | null>(null)
  if (!overview) return <Wait />
  const sound = overview.sound_engine
  const pictures = overview.picture_engine
  const [state, kind] = SOUND[sound.state]
  const models = overview.audio.map((m) => m.name).join(', ')
  return (
    <>
      <p class="mut lead">An engine is the program that runs a model. halOS keeps it apart from the rest of the system, so it can be updated or restarted safely.</p>
      <div class="r">
        <p class="mut sm grow">{updates?.checked ? 'Last checked for updates ' + day(updates.checked) + '.' : 'Not checked for updates since the last start.'} Nothing updates by itself.</p>
        <Btn busy="Checking" run={async () => { await post('/updates/check'); reload(); say('Checked for updates') }}>Check for updates</Btn>
      </div>
      <div class="sh"><h2>Chat</h2><p class="mut">One runs at a time. Using a model switches to its engine.</p></div>
      {[...overview.engines].sort((a, b) => Number(a.experimental) - Number(b.experimental)).map((e) => (
        <section key={e.id} class="pn c">
          <div class="r">
            <div class="grow">
              <div class="r"><h3>{e.name}</h3>{e.id === 'halogen' && <Egg><Chip kind="in2">Recommended</Chip></Egg>}{e.experimental && <Chip kind="wa">Experimental</Chip>}<EngineChip e={e} /></div>
              <p class="mut" style={{ marginTop: '4px' }}>{e.description}</p>
              <p class="mut sm" style={{ marginTop: '6px' }}>{e.model ? 'Model: ' + e.model.name + '. ' : ''}Version {e.version}<Issues name={e.name} url={e.issues_url} /></p>
            </div>
            <StartStop e={e} />
            <a class={'b' + (e.state === 'not_set_up' ? '' : ' p')} href={'#/engines/' + e.id}>Settings</a>
          </div>
          {updates?.items.filter((u) => u.id === e.id).map((u) => <Newer key={u.id} u={u} checked={!!updates.checked} open={() => setOpen(u)} choose={() => setPick(u)} />)}
          <Progress e={e} />
        </section>
      ))}
      <SwitchModels />
      <div class="sh"><h2>Music and sound effects</h2><p class="mut">Runs beside your chat model and never takes its place.</p></div>
      <section class="pn c">
        <div class="r">
          <div class="grow">
            <div class="r"><h3>{sound.name}</h3><Chip kind={kind}>{state}</Chip></div>
            <p class="mut" style={{ marginTop: '4px' }}>Songs and sound effects from a description. It starts by itself when one is asked for. New versions come with halOS updates.</p>
            <p class="mut sm" style={{ marginTop: '6px' }}>{models ? (overview.audio.length > 1 ? 'Models: ' : 'Model: ') + models + '. ' : ''}Version {sound.version}<Issues name={sound.name} url={sound.issues_url} /></p>
          </div>
          <a class={'b' + (sound.state === 'no_model' ? ' p' : '')} href={sound.state === 'downloading' ? '#/models/downloads' : '#/chat/sounds'}>
            {sound.state === 'no_model' ? 'Choose a model' : sound.state === 'downloading' ? 'See the download' : 'Make music or sounds'}
          </a>
        </div>
      </section>
      <div class="sh"><h2>Pictures</h2><p class="mut">Runs beside your chat model and never takes its place.</p></div>
      <section class="pn c">
        <div class="r">
          <div class="grow">
            <div class="r"><h3>{pictures.name}</h3><Chip kind={SOUND[pictures.state][1]}>{pictures.state === 'busy' ? 'Making a picture' : SOUND[pictures.state][0]}</Chip></div>
            <p class="mut" style={{ marginTop: '4px' }}>Pictures from a description, and changes to a picture of yours. It starts by itself when one is asked for. New versions come with halOS updates.</p>
            <p class="mut sm" style={{ marginTop: '6px' }}>{overview.images.length ? (overview.images.length > 1 ? 'Models: ' : 'Model: ') + overview.images.map((m) => m.name).join(', ') + '. ' : ''}Version {pictures.version}<Issues name={pictures.name} url={pictures.issues_url} /></p>
          </div>
          <a class={'b' + (pictures.state === 'no_model' ? ' p' : '')} href={pictures.state === 'downloading' ? '#/models/downloads' : '#/chat/pictures'}>
            {pictures.state === 'no_model' ? 'Choose a model' : pictures.state === 'downloading' ? 'See the download' : 'Make pictures'}
          </a>
        </div>
      </section>
      {open && <Install u={open} close={() => setOpen(null)} done={reload} />}
      {pick && <Versions u={pick} close={() => setPick(null)} done={reload} />}
    </>
  )
}
