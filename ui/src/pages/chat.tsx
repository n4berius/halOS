// A plain chat with the running model. The conversation lives in this tab's memory only.
import { useEffect, useLayoutEffect, useReducer, useRef } from 'preact/hooks'
import type { EngineSummary } from '../api'
import { Progress, start } from '../engine'
import { num } from '../format'
import { Markdown } from '../markdown'
import { ask, isAdmin, signedOut, theEngine, useStore } from '../store'
import { Btn, Copy, RemovedBanner, Wait } from '../ui'

interface Message { role: 'user' | 'assistant'; text: string; thinking: string; speed?: number; error?: string; stopped?: boolean; cut?: boolean }

// Kept outside the component so that a reply goes on while you look at another page.
const talk = { list: [] as Message[], draft: '', owner: '', abort: null as AbortController | null, redraw: () => {} }
let queued = false
const redraw = () => { if (!queued) { queued = true; setTimeout(() => { queued = false; talk.redraw() }, 40) } }

const words = (e: unknown): string => typeof e === 'string' ? e : (e as { message?: string })?.message ?? ''

async function send(model: string) {
  const text = talk.draft.trim()
  if (!text || talk.abort) return
  talk.draft = ''
  talk.list.push({ role: 'user', text, thinking: '' })
  await answer(model)
}
async function answer(model: string) {
  const messages = talk.list.filter((m) => m.text).map((m) => ({ role: m.role, content: m.text }))
  const me: Message = { role: 'assistant', text: '', thinking: '' }
  talk.list.push(me)
  const abort = (talk.abort = new AbortController())
  redraw()
  try {
    const r = await fetch('/v1/chat/completions', { method: 'POST', signal: abort.signal, headers: { 'content-type': 'application/json' }, body: JSON.stringify({ model, messages, stream: true }) })
    if (r.status === 401) signedOut()
    if (!r.ok || !r.body) throw new Error(words((await r.json().catch(() => ({}))).error) || 'The engine did not answer (' + r.status + ').')
    const reader = r.body.pipeThrough(new TextDecoderStream()).getReader()
    let rest = ''
    const line = (l: string) => {
      if (!l.startsWith('data:')) return
      const data = l.slice(5).trim()
      if (!data || data === '[DONE]') return
      const d = JSON.parse(data)
      if (d.error) throw new Error(words(d.error) || 'The engine stopped with an error.')
      const c = d.choices?.[0]
      if (c?.delta?.reasoning_content) me.thinking += c.delta.reasoning_content
      if (c?.delta?.content) me.text += c.delta.content
      if (c?.finish_reason === 'length') me.cut = true
      if (d.timings?.predicted_per_second) me.speed = d.timings.predicted_per_second
      redraw()
    }
    for (;;) {
      const { done, value } = await reader.read()
      const all = (rest + (value ?? '')).split('\n')
      rest = done ? '' : all.pop()!
      all.forEach(line)
      if (done) break
    }
    if (!me.text && !me.thinking) me.error = 'The model sent an empty reply.'
  } catch (e) {
    if (abort.signal.aborted) me.stopped = true
    else me.error = e instanceof TypeError ? 'The connection to halOS was lost.' : (e as Error).message
  }
  if (talk.abort === abort) talk.abort = null
  redraw()
}
const clear = () => { talk.abort?.abort(); talk.abort = null; talk.list = []; redraw() }

export function Chat() {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's chat.
  if (session?.user && talk.owner !== session.user.name) { clear(); talk.draft = ''; talk.owner = session.user.name }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  const box = useRef<HTMLTextAreaElement>(null)
  const follow = useRef(true)
  useEffect(() => {
    talk.redraw = () => tick(undefined as never)
    const f = () => { follow.current = document.documentElement.scrollHeight - innerHeight - scrollY < 80 }
    addEventListener('scroll', f, { passive: true })
    return () => { talk.redraw = () => {}; removeEventListener('scroll', f) }
  }, [])
  useLayoutEffect(() => { if (follow.current && talk.list.length) scrollTo(0, document.documentElement.scrollHeight) })
  useLayoutEffect(() => { const b = box.current; if (b) { b.style.height = 'auto'; b.style.height = b.scrollHeight + 'px' } })

  const e = theEngine(overview)
  const ready = e?.state === 'running'
  // Ready to type at once, except on a touch screen where that would open the keyboard.
  useEffect(() => { if (ready && matchMedia('(hover: hover)').matches) box.current?.focus({ preventScroll: true }) }, [ready])
  if (!overview) return <Wait />
  const busy = !!talk.abort
  const submit = () => { if (ready && e) { follow.current = true; send(e.model_name) } }
  const again = () => { talk.list.pop(); if (e) answer(e.model_name) }
  return (
    <div class="chat">
      {e?.model?.refusals_removed && <RemovedBanner />}
      {talk.list.length > 0 && <div class="r"><span class="mut sm fill">{e?.model?.name}</span><Btn run={() => talk.list.length > 2 ? ask({ title: 'Start a new chat?', text: 'halOS does not keep this conversation.', ok: 'New chat', run: async () => clear() }) : clear()}>New chat</Btn></div>}
      {(ready || talk.list.length > 0) && <div class="msgs">
        {!talk.list.length && ready && <section class="pn c"><h2>Ask {e.model?.name} anything</h2><p class="mut">It runs on this machine, and what you write stays here. Replies can be wrong, so check what matters. The chat is gone when you close or reload this page.</p></section>}
        {talk.list.map((m, i) => m.role === 'user' ? <div key={i} class="msg user"><span class="vh">You: </span>{m.text}</div> : <Reply key={i} m={m} live={busy && i === talk.list.length - 1} last={i === talk.list.length - 1} again={ready && !busy ? again : undefined} />)}
        <div class="vh" role="status">{busy ? 'The model is answering' : ''}</div>
      </div>}
      {!ready && <NotReady e={e} />}
      {ready && <div class="ask">
        <form onSubmit={(ev) => { ev.preventDefault(); submit() }}>
          <textarea ref={box} rows={1} aria-label="Your message" placeholder="Write a message" value={talk.draft}
            onInput={(ev) => { talk.draft = ev.currentTarget.value; tick(undefined as never) }}
            onKeyDown={(ev) => { if (ev.key === 'Enter' && !ev.shiftKey && !ev.isComposing) { ev.preventDefault(); submit() } }} />
          {busy ? <button type="button" class="b" onClick={() => talk.abort?.abort()}>Stop</button> : <button class="b p" disabled={!talk.draft.trim()}>Send</button>}
        </form>
      </div>}
    </div>
  )
}

function Reply({ m, live, last, again }: { m: Message; live: boolean; last: boolean; again?: () => void }) {
  return (
    <div class="msg bot">
      <span class="vh">Reply: </span>
      {m.thinking && <details class="think"><summary>{live && !m.text ? 'Thinking' : 'Show the thinking'}{live && !m.text && <span class="spin" />}</summary><div>{m.thinking}</div></details>}
      {live && !m.text && !m.thinking && <p class="mut r"><span class="spin" />Reading your message</p>}
      {m.text && <Markdown text={m.text} />}
      {m.error && <p class="err" role="alert">{m.error}</p>}
      {m.stopped && <p class="mut sm">You stopped this reply.</p>}
      {m.cut && <p class="mut sm">The reply reached its length limit. Ask the model to continue.</p>}
      {!live && <div class="r">
        {m.text && <Copy text={m.text} />}
        {last && again && <Btn run={again}>Try again</Btn>}
        {m.speed && <span class="mut sm">{num(m.speed, m.speed < 10 ? 1 : 0)} tokens per second</span>}
      </div>}
    </div>
  )
}

function NotReady({ e }: { e: EngineSummary | null }) {
  const admin = isAdmin()
  const starting = e?.state === 'installing' || e?.state === 'starting'
  return (
    <section class="pn c">
      <h2>{starting ? 'The model is starting' : e?.state === 'failed' ? 'The model did not start' : e?.model ? 'The model is not running' : 'No model yet'}</h2>
      {e && (starting || (admin && e.state === 'failed')) && <Progress e={e} />}
      {starting ? <p class="mut">The chat opens here as soon as it is ready.</p>
        : !admin ? <p class="mut">Ask the person who manages this machine to {e?.model ? 'start it' : 'set one up'}. This page updates by itself.</p>
          : !e?.model ? <><p class="mut">To chat, you first choose a model and download it to this machine.</p><a class="b p" href="#/models">Choose a model</a></>
            : <><p class="mut">{e.model.name} is on this machine. It takes a few minutes to load after you start it.</p><div class="r"><Btn kind="p" busy="Starting" run={() => start(e)}>{e.state === 'failed' ? 'Try again' : 'Start ' + e.name}</Btn>{e.state === 'failed' && <a class="b" href={'#/engines/' + e.id + '/log'}>See the log</a>}</div></>}
    </section>
  )
}
