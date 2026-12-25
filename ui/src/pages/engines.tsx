import { Progress, StartStop } from '../engine'
import { useStore } from '../store'
import { Chip, EngineChip, Wait } from '../ui'

export function Engines() {
  const { overview } = useStore()
  if (!overview) return <Wait />
  return (
    <>
      <p class="mut lead">An engine is the program that runs a model. halOS keeps it apart from the rest of the system, so it can be updated or restarted safely.</p>
      {overview.engines.map((e) => (
        <section key={e.id} class="pn c">
          <div class="r">
            <div class="grow">
              <div class="r"><h2>{e.name}</h2><EngineChip e={e} />{e.experimental && <Chip kind="wa">Experimental</Chip>}</div>
              <p class="mut" style={{ marginTop: '4px' }}>{e.description}</p>
              <p class="mut sm" style={{ marginTop: '6px' }}>{e.model ? 'Model: ' + e.model.name + '. ' : ''}Version {e.version}</p>
            </div>
            <StartStop e={e} />
            <a class={'b' + (e.state === 'not_set_up' ? '' : ' p')} href={'#/engines/' + e.id}>Settings</a>
          </div>
          <Progress e={e} />
        </section>
      ))}
    </>
  )
}
