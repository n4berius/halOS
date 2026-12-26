// The engines, grouped by what they make. The names of the groups are those of Models, Installed.
import { useState } from 'preact/hooks'
import { post, type SoundEngine, type Update, type Updates } from '../api'
import { Installing, Progress, StartStop, install, uninstall } from '../engine'
import { Egg } from '../egg'
import { bytes, web } from '../format'
import { say, useGet, useStore } from '../store'
import { Btn, Chip, EngineChip, Wait } from '../ui'
import { SwitchModels } from './switching'
import { Install, Versions, day } from './updates'

const SOUND: Record<SoundEngine['state'], [string, '' | 'ok' | 'in2']> = {
  no_model: ['No model yet', ''], downloading: ['Downloading', 'in2'], ready: ['Ready', 'ok'], busy: ['Making a sound', 'ok'],
}

/** What an add-on's or engine's container takes, in the line under its name. */
const takes = (p: { installed: boolean; disk: number }) => p.installed && p.disk ? ', ' + bytes(p.disk) + ' on the system drive' : ''

// Sounds and pictures: they run beside the chat model, and start by themselves.
function AddOn({ id, e, state, about, models, open, make, done }: {
  id: 'audio' | 'images'; e: SoundEngine; state: [string, '' | 'ok' | 'in2']; about: string
  models: string[]; open: string; make: string; done: () => void
}) {
  const [label, kind] = e.installing ? ['Installing', 'in2' as const] : !e.installed && e.state !== 'downloading' ? ['Not installed', '' as const] : state
  return (
    <section class="pn c">
      <div class="r">
        <div class="grow">
          <div class="r"><h3>{e.name}</h3><Chip kind={kind}>{label}</Chip></div>
          <p class="mut" style={{ marginTop: '4px' }}>{about}</p>
          <p class="mut sm" style={{ marginTop: '6px' }}>{models.length ? (models.length > 1 ? 'Models: ' : 'Model: ') + models.join(', ') + '. ' : ''}Version {e.version}{takes(e)}<Issues name={e.name} url={e.issues_url} /></p>
        </div>
        {(e.installed || e.state === 'no_model' || e.state === 'downloading') && (
          <a class={'b' + (e.state === 'no_model' ? ' p' : '')} href={e.state === 'downloading' ? '#/models/downloads' : open}>
            {e.state === 'no_model' ? 'Choose a model' : e.state === 'downloading' ? 'See the download' : make}
          </a>
        )}
        {!e.installed && !e.installing && e.state !== 'downloading' && <Btn busy="Installing" label={'Install ' + e.name} run={() => install(id)}>Install</Btn>}
        {e.installed && !e.installing && <Btn kind="d" busy="Checking" label={'Uninstall ' + e.name} run={() => uninstall(id, e.name, done)}>Uninstall</Btn>}
      </div>
      <Installing id={id} name={e.name} installing={e.installing} error={e.install_error} />
    </section>
  )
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
  const drive = overview.system_drive
  const tools = overview.bench_tools
  return (
    <>
      <p class="mut lead">An engine is the program that runs a model. halOS keeps it apart from the rest of the system, so it can be updated or restarted safely.</p>
      <p class="mut sm">halOS installs an engine when you first use it, and you can uninstall the ones you don’t need.{drive ? ' Free on the system drive, where they are kept: ' + bytes(drive.free) + '.' : ''}</p>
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
              <p class="mut sm" style={{ marginTop: '6px' }}>{e.model ? 'Model: ' + e.model.name + '. ' : ''}Version {e.version}{takes(e)}<Issues name={e.name} url={e.issues_url} /></p>
            </div>
            {!e.installed && (e.state === 'not_set_up' || e.state === 'stopped') ? <>
              {e.state === 'not_set_up' && <a class="b p" href={'#/models/get/' + e.id}>Choose a model</a>}
              {!e.installing && <Btn busy="Installing" label={'Install ' + e.name} run={() => install(e.id)}>Install</Btn>}
            </> : <StartStop e={e} />}
            <a class={'b' + (e.state === 'not_set_up' || !e.installed ? '' : ' p')} href={'#/engines/' + e.id}>Settings</a>
            {e.installed && !e.installing && e.state !== 'installing' && e.state !== 'starting' && <Btn kind="d" busy="Checking" label={'Uninstall ' + e.name} run={() => uninstall(e.id, e.name, reload)}>Uninstall</Btn>}
          </div>
          {updates?.items.filter((u) => u.id === e.id && (e.installed || u.busy || u.message)).map((u) => <Newer key={u.id} u={u} checked={!!updates.checked} open={() => setOpen(u)} choose={() => setPick(u)} />)}
          <Progress e={e} />
        </section>
      ))}
      <SwitchModels />
      <div class="sh"><h2>Music and sound effects</h2><p class="mut">Runs beside your chat model and never takes its place.</p></div>
      <AddOn id="audio" e={sound} state={SOUND[sound.state]} models={overview.audio.map((m) => m.name)} open="#/chat/sounds" make="Make music or sounds" done={reload}
        about="Songs and sound effects from a description. It starts by itself when one is asked for. New versions come with halOS updates." />
      <div class="sh"><h2>Pictures</h2><p class="mut">Runs beside your chat model and never takes its place.</p></div>
      <AddOn id="images" e={pictures} state={pictures.state === 'busy' ? ['Making a picture', 'ok'] : SOUND[pictures.state]} models={overview.images.map((m) => m.name)} open="#/chat/pictures" make="Make pictures" done={reload}
        about="Pictures from a description, and changes to a picture of yours. It starts by itself when one is asked for. New versions come with halOS updates." />
      {tools && <>
        <div class="sh"><h2>Benchmark tools</h2><p class="mut">The programs that Benchmarks runs.</p></div>
        <section class="pn c">
          <div class="r">
            <p class="grow">{bytes(tools.disk)} on the system drive. The next benchmark downloads them again.</p>
            <Btn kind="d" busy="Checking" label="Uninstall the benchmark tools" run={() => uninstall('bench', 'the benchmark tools')}>Uninstall</Btn>
          </div>
        </section>
      </>}
      {open && <Install u={open} close={() => setOpen(null)} done={reload} />}
      {pick && <Versions u={pick} close={() => setPick(null)} done={reload} />}
    </>
  )
}
