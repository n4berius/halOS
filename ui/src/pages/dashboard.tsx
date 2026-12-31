import type { EngineDetail, EngineNow, EngineSummary, History, InstalledModel, Metrics, Models } from '../api'
import { Alerts } from '../app'
import { CHARTS, Chart, historyOf, seconds } from '../charts'
import { CheckedUpdate, Progress, StartStop, WentBack, use, wakeTime } from '../engine'
import { bytes, duration, num } from '../format'
import { activeJobs, go, theEngine, useGet, useStore } from '../store'
import { Bar, Btn, CopyLine, EngineChip, Fit, MemoryMap, RemovedBanner, RemovedMark, Spark, Wait, left, part } from '../ui'
import { CostPanel } from './costs'
import { Tally } from './usage'

export function Dashboard() {
  const { overview } = useStore()
  const metrics = useGet<History>(historyOf('1h'), '', 10000)
  const e = theEngine(overview)
  if (!overview) return <Wait />
  return (
    <div class="over">
      {e && (e.model ? <Status e={e} /> : <NextStep e={e} />)}
      {overview.alerts.length > 0 && <section class="pn c"><h2>Needs you</h2><Alerts /></section>}
      <div class="trio">
        {overview.engine_now && <EnginePanel now={overview.engine_now} data={metrics.data} />}
        <Tally />
        <CostPanel />
      </div>
      <div class="pair">
        <Chart def={{ ...CHARTS.engine[0], help: undefined }} data={metrics.data} />
        <Chart def={CHARTS.system[0]} data={metrics.data} />
      </div>
      <section class="pn c"><h2>Connect an app</h2>
        <CopyLine text={location.origin + '/v1'} />
        <p class="mut sm">Any app that speaks the OpenAI or Anthropic API works.{e?.model_name && <> Model name: <span class="mono">{e.model_name}</span>.</>} <a href="#/connect">Set up an app</a></p>
      </section>
    </div>
  )
}

// A few numbers about the engine: how it is now, or over the last hour where a moment says nothing.
function EnginePanel({ now, data }: { now: EngineNow; data: History | null | undefined }) {
  const live = useStore().overview!.now
  const usual = data?.average
  const past = (k: keyof Metrics) => data?.points.map((p) => p[k]) ?? []
  const rows: [string, string | null, keyof Metrics][] = [
    ['Conversation memory used', live?.pool_used != null ? num(live.pool_used) + '%' : null, 'pool_used'],
    ['Replies being written', live?.requests != null ? num(live.requests) + (now.slots ? ' of ' + num(now.slots) : '') : null, 'requests'],
    ['Waiting', live?.queued != null ? num(live.queued) : null, 'queued'],
    ['Wait for first word', usual?.first_token_s != null ? seconds(usual.first_token_s) : null, 'first_token_s'],
    ['Prompt text reused', usual?.cache_hit != null ? num(usual.cache_hit) + '%' : null, 'cache_hit'],
    ['Right guesses', usual?.draft_hit != null ? num(usual.draft_hit) + '%' : null, 'draft_hit'],
  ]
  const shown = rows.filter((r) => r[1] !== null)
  if (!shown.length) return null
  return (
    <section class="pn c">
      <div class="r"><h2>Engine</h2><span class="sp" /><a href="#/reporting/engine">See the charts</a></div>
      <dl class="tally even">{shown.map(([name, value, k]) => <div key={name}><dt>{name}</dt><dd>{value}<Spark values={past(k)} /></dd></div>)}</dl>
      <p class="mut sm">Lines show the last hour. First word, reused and guesses are its average.</p>
    </section>
  )
}

/** What halOS takes for itself. It is a part of the memory bar above. */
function Own() {
  const { overview } = useStore()
  const parts = overview?.own ?? []
  if (!parts.length) return null
  const all = parts.reduce((a, p) => ({ memory: a.memory + p.memory, cpu: a.cpu + p.cpu }), { memory: 0, cpu: 0 })
  const cpu = (n: number) => (n > 0 && n < 0.1 ? 'under 0.1' : num(n, 1)) + '%'
  return (
    <details>
      <summary>halOS itself uses {bytes(all.memory)} of memory and {cpu(all.cpu)} of the processor</summary>
      <dl class="own">{parts.map((p) => <div key={p.name}><dt>{p.name}</dt><dd>{bytes(p.memory)}, {cpu(p.cpu)}</dd></div>)}</dl>
      <p class="mut sm">Measured now, without the engine.</p>
    </details>
  )
}

function Status({ e }: { e: EngineSummary }) {
  const { data } = useGet<EngineDetail>('/engines/' + e.id, e.state + e.model?.id)
  return (
    <section class="pn c first" data-tour="status">
      <div class="r"><h2>{e.name}</h2><span class="mut">Version {e.version}</span><EngineChip e={e} /></div>
      <div>
        <div class="big named">{e.model?.accepted && <RemovedMark accepted={e.model.accepted} />}<span>{e.model?.name}</span></div>
        <p class="mut" style={{ marginTop: '6px' }}>{e.state === 'running' ? 'Ready to answer.' + (e.since ? ' Running for ' + duration(Date.now() / 1000 - e.since) + '.' : '') : e.state === 'asleep' ? `Asleep${e.since ? ' for ' + duration(Date.now() / 1000 - e.since) : ''}, so its memory is free. The next message or request wakes it, which takes ${wakeTime(e)}.` : e.state === 'stopped' ? 'Start it to chat or connect apps.' : ''}</p>
      </div>
      {e.model?.refusals_removed && !e.model.accepted && <RemovedBanner />}
      <Progress e={e} />
      <WentBack />
      <CheckedUpdate />
      <div class="r">
        {(e.state === 'running' || e.state === 'asleep') && <a class="b p" href="#/chat">Open chat</a>}
        <StartStop e={e} primary />
        <a class="b" href={'#/engines/' + e.id}>Settings</a>
        {e.state === 'failed' && <a class="b" href={'#/engines/' + e.id + '/log'}>See the log</a>}
      </div>
      {data && data.estimate.segments.length > 0 && <>
        <div class="r"><h3>Memory</h3><Fit est={data.estimate} /></div>
        <MemoryMap est={data.estimate} height={14} legend="small" />
        <Own />
      </>}
    </section>
  )
}

// Nothing is set up yet: say what to do next, and follow the first download here.
function NextStep({ e }: { e: EngineSummary }) {
  const { overview } = useStore()
  const job = activeJobs(overview).find((j) => j.kind === 'model')
  const models = useGet<Models>('/models', job?.id)
  // One whose engine is installed first. It can be another engine than the one shown here.
  const engineOf = (m?: InstalledModel) => overview?.engines.find((x) => x.id === m?.engine)
  const mains = models.data?.installed.filter((m) => m.kind === 'main' && m.engine) ?? []
  const ready = mains.find((m) => engineOf(m)?.installed) ?? mains[0]
  const best = models.data?.recommended.find((m) => m.best) ?? models.data?.recommended[0]
  if (job) return (
    <section class="pn c first" data-tour="status">
      <h2>Download</h2>
      <div class="big">{job.title}</div>
      <Bar part={part(job)} label={job.title} />
      <p class="mut">{job.state === 'paused' ? 'Paused. ' : ''}{bytes(job.done)}{job.total ? ' of ' + bytes(job.total) : ''}. {left(job) || job.message}</p>
      <p class="mut">You can close this page. The download goes on, and you start the model when it is finished.</p>
      <a class="b" href="#/models/downloads">See downloads</a>
    </section>
  )
  if (ready) return <Ready m={ready} now={e} its={engineOf(ready) ?? e} />
  return (
    <section class="pn c first" data-tour="status">
      <h2>Next step</h2>
      <div class="big">Choose a model</div>
      <p class="mut lead">A model is what answers you. halOS has picked the ones that suit this machine. Nothing downloads until you choose it.</p>
      {best && <p><b>Best match here: {best.name}.</b> <span class="mut">{best.text} The download is {bytes(best.download)}.</span></p>}
      <a class="b p" href="#/models">Choose a model</a>
    </section>
  )
}
const Ready = ({ m, now, its }: { m: InstalledModel; now: EngineSummary; its: EngineSummary }) => (
  <section class="pn c first" data-tour="status">
    <h2>Next step</h2>
    <div class="big">Start {m.name}</div>
    <p class="mut lead">It is on this machine and ready to use. halOS {its.installed ? 'sets up ' + its.name : 'installs ' + its.name + ' and sets it up'} with the recommended settings, or those this model had before. The first start can take several minutes.</p>
    <div class="r"><Btn kind="p" busy="Starting" run={() => use(m, now)}>Use this model</Btn><Btn run={() => go('/models')}>Look at other models</Btn></div>
  </section>
)
