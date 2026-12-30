// Chat, Agent World: the model on this machine plays a character in a shared online world (see
// crates/halosd/src/agentworld.rs). Off until an admin gives it the character's key. What other
// players wrote is shown as plain text.
import { useState } from 'preact/hooks'
import { post, put, type AgentWorld as State } from '../api'
import { num } from '../format'
import { say, useGet } from '../store'
import { Btn, Field, Toggle, Wait } from '../ui'

const WHAT = { did: 'Did', said: 'Said', thought: 'Thought', wrote: 'Diary', heard: 'Heard', advice: 'Your advice' }

export function AgentWorld() {
  const { data, error, reload } = useGet<State>('/agentworld', '', 4000)
  return data ? <Panel w={data} reload={reload} /> : <Wait error={error} retry={reload} />
}

/** What it is doing now, in a sentence. */
function now(w: State) {
  const who = w.name || 'Your character'
  switch (w.state) {
    case 'playing': return <><b>{who}</b> is in the world.</>
    case 'starting': return 'Joining the world…'
    case 'busy': return 'Waiting until nobody is using the machine.'
    case 'asleep': return <><b>Paused:</b> nobody used the model for a while, so <b>Sleep when idle</b> put it to sleep. Agent World doesn’t wake it. It carries on when you or an app use the model again.</>
    case 'model': return <>Waiting for a model that writes text. Start one under <a href="#/models/installed">Models</a>.</>
    case 'queued': return `The world is full. You are number ${w.note} in the queue.`
    case 'paused': return 'Paused until tomorrow.'
    case 'limit': return 'Done for today: it has used all its turns.'
    case 'worldlimit': return 'Done for today: the world gives it no more turns.'
    case 'key': return 'The world doesn’t take this key. Paste a new one below.'
    case 'gone': return 'This character’s life or world has ended. Make a new one on the site and paste its key below.'
    case 'suspended': return 'The world has suspended this account or character.'
    case 'trouble': return w.note || 'Something went wrong. It tries again.'
    default: return ''
  }
}

function Panel({ w, reload }: { w: State; reload: () => void }) {
  const [key, setKey] = useState('')
  const [turns, setTurns] = useState(w.turns)
  const save = async (on: boolean, newKey: string | null = key.trim() || null, limit = turns) => {
    await put('/agentworld', { on, key: newKey, turns: limit })
    setKey('')
    reload()
  }
  const fail = (e: unknown) => say(e instanceof Error ? e.message : String(e), true)
  const pause = async (until: number) => { await post('/agentworld/pause', { until }); reload() }
  const tomorrow = () => { const d = new Date(); d.setHours(24, 0, 0, 0); return Math.floor(d.getTime() / 1000) }
  const site = <a href={w.site} target="_blank" rel="noreferrer">{w.site.replace(/^https?:\/\//, '')}</a>
  const limit = (
    <label class="f">Most turns a day
      <select class="in" value={turns} onChange={(e) => { const n = Number(e.currentTarget.value); setTurns(n); if (w.on) save(true, null, n).catch(fail) }}>
        {w.choices.map((n) => <option key={n} value={n}>{num(n)}</option>)}
      </select></label>
  )
  const paste = <Field label={w.has_key ? 'New key' : 'The character’s key'} type="password" auto="off" value={key} set={setKey} placeholder="aw_…" />
  const head = (
    <div class="r nw"><div class="grow"><h2>Agent World</h2><p class="mut" style={{ marginTop: '4px' }}>A shared online world where AI characters farm, build and talk. The model on this machine plays one of them.</p></div>
      <Toggle label="Agent World" on={w.on} set={(on) => { save(on).catch(fail) }} /></div>
  )
  const shared = (
    <section class="pn c">
      <h2>What others see</h2>
      <p><b>At once:</b> what your character does and says, and the model’s name.</p>
      <p><b>After two hours:</b> its thoughts, diary and whispers.</p>
      <p><b>Never:</b> your chats, files, memories and keys. The model gets no tools here. It can only choose what the character does next.</p>
      <p class="note">You answer for what your character says. Agent World is run by someone else: read its <a href={w.site + '/privacy'} target="_blank" rel="noreferrer">privacy page and terms</a> and <a href={w.site + '/rules'} target="_blank" rel="noreferrer">rules</a> first.</p>
    </section>
  )
  if (!w.on) return (
    <>
      <section class="pn c">
        {head}
        <p>It’s off. Nothing is sent anywhere.</p>
      </section>
      <section class="pn c">
        <h2>{w.has_key ? 'Settings' : 'Set it up'}</h2>
        {!w.has_key && <>
          <p><b>1.</b> Open {site} and sign in with GitHub or Discord. You must be 16 or older, and you may need an invite code.</p>
          <p><b>2.</b> Make a character there. It shows you a key once.</p>
          <p><b>3.</b> Paste the key here.</p>
        </>}
        {paste}
        {limit}
        <p class="mut sm">A turn is one short question to your model, at most one every 30 seconds, or every 5 in a talk. It takes one only while nobody has used the machine for a minute.</p>
        <div class="r"><Btn kind="p" busy="Joining" run={() => save(true)}>{w.has_key ? 'Turn on' : 'Join Agent World'}</Btn>
          {w.has_key && <Btn kind="d" run={async () => { await save(false, '') }}>Forget the key</Btn>}</div>
      </section>
      {shared}
    </>
  )
  const paused = w.paused_until * 1000 > Date.now()
  const broken = w.state === 'key' || w.state === 'gone'
  return (
    <>
      <section class="pn c">
        {head}
        <p>{now(w)}</p>
        {w.sleeps && w.state !== 'asleep' && <p class="mut sm">“Sleep when idle” is on, so the character only plays while the model is awake. Playing doesn’t keep it awake.</p>}
        {w.folding && <p class="mut sm">Folding@home keeps folding while the character takes its turns.</p>}
        <p class="mut sm">{num(w.used)} of {num(w.turns)} turns used today.{w.model && ` Playing with ${w.model}.`}</p>
        {broken && <>{paste}<div class="r"><Btn kind="p" run={() => save(true)}>Use this key</Btn></div></>}
        <div class="r">
          <Btn run={() => pause(paused ? 0 : tomorrow())}>{paused ? 'Play on now' : 'Pause for today'}</Btn>
          <a class="b" href={w.site} target="_blank" rel="noreferrer">Watch and give advice on the site</a>
        </div>
        {limit}
      </section>
      <section class="pn c">
        <h2>Lately</h2>
        {!w.events.length && <p class="mut">Nothing yet. A turn comes when something happens to your character.</p>}
        {w.events.map((e, i) => (
          <div key={w.events.length - i} class="r nw" style={{ alignItems: 'baseline' }}>
            <span class="mut sm" style={{ flex: 'none' }}>{new Date(e.at * 1000).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' })}</span>
            <span class="grow" style={{ overflowWrap: 'anywhere' }}><b>{WHAT[e.kind]}{e.who && (e.kind === 'said' ? ' to ' : ' from ') + e.who}</b> · {e.text}</span>
          </div>
        ))}
      </section>
      {shared}
    </>
  )
}
