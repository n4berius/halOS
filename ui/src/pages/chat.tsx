// A chat with the running model. halOS keeps each conversation for the person who had it.
import { useEffect, useLayoutEffect, useReducer, useRef, useState } from 'preact/hooks'
import { api, get, OWN, post, type EngineSummary, type Models, type SavedChat } from '../api'
import { Progress, start, use, wakeTime } from '../engine'
import { ago, bytes, num, short } from '../format'
import { Markdown } from '../markdown'
import { activeJobs, ask, explain, go, isAdmin, leaving, say, signedOut, state, theEngine, useGet, useStore } from '../store'
import { Bar, Btn, Copy, RemovedBanner, RemovedMark, Wait, left, part } from '../ui'
import { MyLimit } from './limits'

interface Message { role: 'user' | 'assistant'; text: string; thinking: string; images?: string[]; speed?: number; error?: string; stopped?: boolean; cut?: boolean; count?: Count }
/** Tokens. The ones of earlier tries at the same reply count too, except in `used`: what the model had in its context at the end. */
interface Count { read: number; known: number /* of those read, still in the engine's memory */; wrote: number; used: number; about?: boolean }
const NONE: Count = { read: 0, known: 0, wrote: 0, used: 0 }
/** Where the conversation stands. */
function total(list: Message[]) {
  const all = { ...NONE, speed: 0 }
  for (const { count: c, speed } of list) {
    if (speed) all.speed = speed
    if (!c) continue
    all.read += c.read; all.known += c.known; all.wrote += c.wrote
    all.used = c.used || all.used
    all.about ||= c.about
  }
  return all
}

// Kept outside the component so that a reply goes on while you look at another page.
const talk = { id: '', list: [] as Message[], draft: '', images: [] as string[], owner: '', abort: null as AbortController | null, redraw: () => {} }
let queued = false
const redraw = () => { if (!queued) { queued = true; setTimeout(() => { queued = false; talk.redraw() }, 40) } }

// A message being written stays when the page loads again, as it does after an update of halOS.
const KEPT = 'unsent'
function keepUnsent() {
  if (!talk.draft && !talk.images.length) return
  const { owner, id, draft, images } = talk
  try { sessionStorage.setItem(KEPT, JSON.stringify({ owner, id, draft, images })) }
  catch { try { sessionStorage.setItem(KEPT, JSON.stringify({ owner, id, draft, images: [] })) } catch { /* private window */ } }
}
addEventListener('pagehide', keepUnsent)
// Signing out ends the reply being written and takes the conversation off the page, also when the chat isn't on
// screen: the next person at this tab must not get it. A message being written waits for its writer.
leaving.add(() => { keepUnsent(); clear(); talk.draft = ''; talk.images = []; talk.owner = '' })
async function unsent(owner: string) {
  let kept: { owner: string; id: string; draft: string; images: string[] }
  try { kept = JSON.parse(sessionStorage.getItem(KEPT) ?? 'null'); sessionStorage.removeItem(KEPT) } catch { return }
  if (kept?.owner !== owner) return
  talk.draft = kept.draft; talk.images = kept.images
  if (!kept.id) return
  const c = await get<{ messages: Message[] }>('/chats/' + kept.id).catch(() => null)
  if (c && talk.owner === owner && !talk.list.length) { talk.id = kept.id; talk.list = c.messages; redraw() }
}

const words = (e: unknown): string => typeof e === 'string' ? e : (e as { message?: string })?.message ?? ''

async function send(model: string) {
  const text = talk.draft.trim()
  if ((!text && !talk.images.length) || talk.abort) return
  talk.list.push({ role: 'user', text, thinking: '', images: talk.images.length ? talk.images : undefined })
  talk.draft = ''
  talk.images = []
  await answer(model)
}
async function answer(model: string, earlier = NONE) {
  const messages = talk.list.filter((m) => m.text || m.images).map((m) => ({
    role: m.role,
    content: m.images ? [...m.images.map((url) => ({ type: 'image_url', image_url: { url } })), ...(m.text ? [{ type: 'text', text: m.text }] : [])] : m.text,
  }))
  talk.id ||= newId()
  // Until the engine tells the real numbers, and if the reply is stopped before that: one token for each part, and four letters a token.
  const asked = talk.list.at(-1)
  const guess = total(talk.list).used + Math.ceil((asked?.text.length ?? 0) / 4)
  let parts = 0, began = 0, last = 0, timed = false
  const set = (read: number, known: number, wrote: number, about?: boolean) => {
    me.count = { read: earlier.read + read, known: earlier.known + known, wrote: earlier.wrote + wrote, used: read + wrote, about: about || earlier.about }
  }
  const kept = { id: talk.id, owner: talk.owner, list: talk.list }
  const me: Message = { role: 'assistant', text: '', thinking: '' }
  talk.list.push(me)
  const abort = (talk.abort = new AbortController())
  redraw()
  try {
    const r = await fetch('/v1/chat/completions', { method: 'POST', signal: abort.signal, headers: { ...OWN, 'content-type': 'application/json' }, body: JSON.stringify({ model, messages, stream: true, stream_options: { include_usage: true } }) })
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
      if (c?.delta?.content || c?.delta?.reasoning_content) {
        parts++
        last = performance.now()
        began ||= last
        const s = (last - began) / 1000
        if (s > 0.5) me.speed = parts / s
        set(guess, 0, parts, true)
      }
      const t = d.timings, u = d.usage
      if (t?.predicted_per_second) { me.speed = t.predicted_per_second; timed = true }
      // A part can hold several tokens. Where the engine gives no speed, its count of them is better.
      else if (!timed && u?.completion_tokens > 1 && last - began > 500) me.speed = (u.completion_tokens - 1) / ((last - began) / 1000)
      if (u?.prompt_tokens) set(u.prompt_tokens, u.prompt_tokens_details?.cached_tokens ?? 0, u.completion_tokens ?? parts)
      else if (t?.predicted_n) set((t.prompt_n ?? 0) + (t.cache_n ?? 0), t.cache_n ?? 0, t.predicted_n)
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
    else {
      me.error = e instanceof TypeError ? 'The connection to halOS was lost.' : (e as Error).message
      // Nobody reads the rest, so the engine can stop writing it.
      abort.abort()
    }
  }
  if (!me.count && earlier !== NONE) me.count = { ...earlier, used: 0 }
  if (talk.abort === abort) talk.abort = null
  redraw()
  await save(kept)
}
export const clear = () => { talk.abort?.abort(); talk.abort = null; talk.id = ''; talk.list = []; redraw() }

// Not crypto.randomUUID: browsers offer that only over HTTPS.
const newId = () => [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, '0')).join('')
const deleted = new Set<string>()

/** A reply can end after another chat was opened, this one was deleted, or someone else signed in. */
async function save(c: { id: string; owner: string; list: Message[] }) {
  if (deleted.has(c.id) || c.owner !== talk.owner || c.owner !== state.session?.user?.name) return
  const first = c.list[0]
  try {
    await api('PUT', '/chats/' + c.id, { title: first.text.replace(/\s+/g, ' ').slice(0, 80) || 'A picture', messages: c.list })
  } catch (e) { say('This chat isn’t saved. ' + explain(e), true) }
}

const SIDE = 1536 // pixels: more takes longer to read and rarely shows more
async function addImages(files: Iterable<File>) {
  for (const f of files) {
    if (!f.type.startsWith('image/')) continue
    if (talk.images.length >= 4) { say('A message can have up to 4 pictures.', true); break }
    try {
      const from = await createImageBitmap(f)
      const by = Math.min(1, SIDE / Math.max(from.width, from.height))
      const c = document.createElement('canvas')
      c.width = Math.max(1, Math.round(from.width * by)); c.height = Math.max(1, Math.round(from.height * by))
      const g = c.getContext('2d')!
      g.fillStyle = '#fff'; g.fillRect(0, 0, c.width, c.height)
      g.drawImage(from, 0, 0, c.width, c.height)
      talk.images = [...talk.images, c.toDataURL('image/jpeg', 0.88)]
    } catch { say('halOS can’t open ' + f.name + '. Try a JPEG or PNG picture.', true) }
  }
  redraw()
}

/** Whether the messages scroll by themselves, as in the panel and on a phone, and not the page. */
const inside = (list: HTMLElement | null) => !!list && getComputedStyle(list).overflowY === 'auto'
const TOUCH = matchMedia('(hover: none)')

/** The whole page, or with `dock` the panel beside the other pages. Both show the same conversation, one at a time. */
export function Chat({ dock }: { sub?: string[]; dock?: { hide: () => void } }) {
  const { overview, session } = useStore()
  // Someone else signed in on this tab: they must not see the last person's chat.
  if (session?.user && talk.owner !== session.user.name) { clear(); talk.draft = ''; talk.images = []; talk.owner = session.user.name; unsent(talk.owner) }
  const [, tick] = useReducer((n: number) => n + 1, 0)
  const [past, setPast] = useState(false)
  const box = useRef<HTMLTextAreaElement>(null)
  const file = useRef<HTMLInputElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const inDock = !!dock
  useEffect(() => {
    talk.redraw = () => tick(undefined as never)
    const f = () => { if (!inside(list.current)) follow.current = document.documentElement.scrollHeight - innerHeight - scrollY < 80 }
    addEventListener('scroll', f, { passive: true })
    return () => { talk.redraw = () => {}; removeEventListener('scroll', f) }
  }, [])
  // On a phone the page is as high as what the keyboard leaves free. Safari moves the page up instead of making it smaller, so move it back.
  useEffect(() => {
    const v = window.visualViewport
    if (inDock || !v) return
    const root = document.documentElement
    const f = () => {
      if (v.scale > 1.01) return
      root.style.setProperty('--seen', v.height + 'px')
      if (inside(list.current) && scrollY) scrollTo(0, 0)
      tick(undefined as never)
    }
    f()
    v.addEventListener('resize', f)
    return () => { v.removeEventListener('resize', f); root.style.removeProperty('--seen') }
  }, [])
  useLayoutEffect(() => {
    if (!follow.current || !talk.list.length) return
    if (list.current && inside(list.current)) list.current.scrollTop = list.current.scrollHeight
    else scrollTo(0, document.documentElement.scrollHeight)
  })
  useLayoutEffect(() => { const b = box.current; if (b) { b.style.height = 'auto'; b.style.height = b.scrollHeight + 'px' } })

  const e = theEngine(overview)
  // While it sleeps, a message wakes it. The reply then waits, and the page stays as it is.
  const audio = !!e?.model?.makes
  const ready = !audio && (e?.state === 'running' || e?.state === 'asleep' || (!!talk.abort && e?.state === 'starting'))
  // Ready to type at once, except in the panel, which must not take the focus from the page, and on a touch screen where that would open the keyboard.
  useEffect(() => { if (ready && !inDock && matchMedia('(hover: hover)').matches) box.current?.focus({ preventScroll: true }) }, [ready])
  if (!overview) return <Wait />
  const busy = !!talk.abort
  const submit = () => { if (ready && e) { follow.current = true; send(e.model_name) } }
  const again = () => { const old = talk.list.pop(); if (e) answer(e.model_name, old?.count) }
  const pick = () => {
    if (e?.images) return file.current?.click()
    ask({
      title: 'Turn on reading pictures?',
      text: 'It takes about 2 GB more memory. Turn on “Read images” in the engine’s settings and apply it.',
      ok: 'Open the settings', run: async () => go('/engines/' + e!.id),
    })
  }
  const buttons = <>
    {talk.list.length > 0 && <Btn run={async () => { clear(); setPast(false) }}>New chat</Btn>}
    <button type="button" class="b" aria-pressed={past} onClick={() => setPast(!past)}>{past ? 'Back to chat' : 'Past chats'}</button>
  </>
  const mark = e?.model?.accepted && <RemovedMark accepted={e.model.accepted} />
  const top = !dock && <div class="r"><span class="mut sm fill named">{mark}<span>{e?.model?.name}</span></span>{buttons}</div>
  const body = past ? <div class="chat">{top}<Past open={() => { follow.current = true; setPast(false) }} /></div> : (
    <div class="chat">
      {top}
      {dock && mark && <div class="named mut sm">{mark}<span>{e?.model?.name}</span></div>}
      {e?.model?.refusals_removed && !e.model.accepted && <RemovedBanner />}
      {(ready || talk.list.length > 0) && <div class="msgs" ref={list} tabIndex={dock ? 0 : undefined} role={dock ? 'region' : undefined} aria-label={dock ? 'Conversation' : undefined} onScroll={(ev) => { const b = ev.currentTarget; if (inside(b)) follow.current = b.scrollHeight - b.scrollTop - b.clientHeight < 80 }}>
        {!talk.list.length && ready && <section class="pn c hello"><h2>Ask {e.model?.name} anything</h2><p class="mut">It runs on this machine, and what you write stays here. Replies can be wrong, so check what matters. Your chats are kept in the encrypted area, and other users don’t see them.</p></section>}
        {talk.list.map((m, i) => m.role === 'user' ? <div key={i} class="msg user"><span class="vh">You: </span>{m.images && <div class="pics">{m.images.map((u, n) => <img key={n} src={u} alt={'Picture ' + (n + 1)} />)}</div>}{m.text}</div> : <Reply key={i} m={m} live={busy && i === talk.list.length - 1} last={i === talk.list.length - 1} waking={e && e.state !== 'running' ? wakeTime(e) : ''} again={ready && !busy ? again : undefined} />)}
        <div class="vh" role="status">{busy ? 'The model is answering' : ''}</div>
      </div>}
      {audio && <section class="pn c"><h2>{e!.model!.name} can’t chat</h2><p class="mut">It makes audio{e!.audio ? '' : ', which ' + e!.name + ' can’t do yet'}. {isAdmin() ? <>To chat, switch to another model under <a href="#/models/installed">Models</a>.</> : 'Ask an admin to switch back to a chat model.'}</p>{(isAdmin() || overview.audio.some((m) => m.makes === 'Music' || m.makes === 'Sound effects')) && <a class="b p" href="#/chat/sounds">Open Music &amp; sounds</a>}</section>}
      {!ready && !audio && (!dock ? <NotReady e={e} /> : <div class={talk.list.length ? 'ask' : 'rest'}>{e && !e.model && isAdmin() ? <Steps e={e} /> : <NotReady e={e} />}</div>)}
      {!ready && talk.list.length > 0 && <Use most={null} />}
      {ready && <div class="ask" data-tour="chat">
        <MyLimit busy={busy} />
        <Use most={e.context} />
        {e.state === 'asleep' && !busy && <p class="mut sm">The model is asleep. Your message wakes it, which takes {wakeTime(e)}.</p>}
        {talk.images.length > 0 && <div class="pics">{talk.images.map((u, n) => <button key={n} type="button" aria-label={'Remove picture ' + (n + 1)} title="Remove" onClick={() => { talk.images = talk.images.filter((_, i) => i !== n); tick(undefined as never) }}><img src={u} alt="" /><span aria-hidden="true">×</span></button>)}</div>}
        <form onSubmit={(ev) => { ev.preventDefault(); submit() }}>
          {(e.images || isAdmin()) && <button type="button" class="b pic" onClick={pick}><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 5M15 9h.01" /></svg><span>Picture</span></button>}
          <input ref={file} type="file" accept="image/*" multiple hidden aria-label="Pictures" onChange={(ev) => { addImages([...ev.currentTarget.files ?? []]); ev.currentTarget.value = '' }} />
          <textarea ref={box} rows={1} aria-label="Your message" placeholder="Write a message" value={talk.draft}
            onInput={(ev) => { talk.draft = ev.currentTarget.value; tick(undefined as never) }}
            onPaste={(ev) => { const f = [...ev.clipboardData?.files ?? []]; if (f.length && e.images) { ev.preventDefault(); addImages(f) } }}
            onKeyDown={(ev) => { if (ev.key === 'Enter' && !TOUCH.matches && !ev.shiftKey && !ev.isComposing) { ev.preventDefault(); submit() } }} />
          {busy ? <button type="button" class="b" onClick={() => talk.abort?.abort()}>Stop</button> : <button class="b p" disabled={!talk.draft.trim() && !talk.images.length}>Send</button>}
        </form>
      </div>}
    </div>
  )
  if (!dock) return body
  return (
    <>
      <header>
        <h2 class="vh">Chat</h2>
        {buttons}<span class="sp" />
        <a class="b" href="#/chat">Full page</a>
        <button type="button" class="b" onClick={dock.hide}>Hide</button>
      </header>
      {body}
    </>
  )
}

/** How full the model's context is, how fast it writes, and the tokens of the whole conversation. */
function Use({ most }: { most: number | null }) {
  const t = total(talk.list)
  if (!t.read) return null
  const part = most ? Math.min(t.used / most, 1) : null
  const percent = part === null ? '' : part > 0 && part < 0.01 ? 'under 1%' : num(part * 100) + '%'
  const speed = t.speed ? num(t.speed, t.speed < 10 ? 1 : 0) : ''
  return (
    <>
      {part !== null && part >= 0.9 && <p class="note wa sm">This chat has almost filled the model’s context. Start a new chat soon, or the model can’t answer any more.</p>}
      <details class="use sm">
        <summary>
          <span>Context {percent || short(t.used)}</span>
          {speed && <span>{speed} tokens/s</span>}
          <span>{short(t.read)} in</span><span>{short(t.wrote)} out</span>
        </summary>
        <dl>
          <div><dt>Context used</dt><dd>{num(t.used)}{most ? ' of ' + num(most) : ''} tokens</dd></div>
          {part !== null && <Bar part={part} label="Context used" />}
          <p class="mut">What the model keeps in mind of this chat. When it is full, start a new one.</p>
          {speed && <div><dt>Writing speed</dt><dd>{speed} tokens per second</dd></div>}
          <div><dt>Tokens in</dt><dd>{num(t.read)}</dd></div>
          <p class="mut">The model reads the whole chat again for every reply.{t.known > 0 && ` ${num(t.known)} of these were still in memory and took almost no time.`}</p>
          <div><dt>Tokens out</dt><dd>{num(t.wrote)}</dd></div>
          <p class="mut">Its replies and its thinking.{t.about && ' Replies that were stopped are counted roughly.'}</p>
        </dl>
      </details>
    </>
  )
}

function Past({ open }: { open: () => void }) {
  const { data, error, reload } = useGet<SavedChat[]>('/chats')
  if (!data) return <Wait error={error} retry={reload} />
  const show = async (c: SavedChat) => {
    const { messages } = await get<{ messages: Message[] }>('/chats/' + c.id)
    clear()
    talk.id = c.id
    talk.list = messages
    open()
  }
  const remove = async (c: SavedChat) => {
    deleted.add(c.id)
    await api('DELETE', '/chats/' + c.id)
    if (talk.id === c.id) clear()
    reload()
  }
  return (
    <section class="pn c past">
      <div class="r"><h2 class="fill">Past chats</h2>{data.length > 0 && <button type="button" class="b" onClick={() => ask({ title: 'Delete all your chats?', text: 'They can’t be brought back.', ok: 'Delete all', danger: true, run: async () => { data.forEach((c) => deleted.add(c.id)); await api('DELETE', '/chats'); clear(); reload() } })}>Delete all</button>}</div>
      {!data.length ? <p class="mut">None yet. Your chats show here after the first reply.</p> : <div class="rows">{data.map((c) => (
        <div key={c.id} class="r nw">
          <div class="fill"><b>{c.title}</b><div class="mut sm">{ago(c.updated)}</div></div>
          <Btn label={'Open ' + c.title} run={() => show(c)}>Open</Btn>
          <button type="button" class="b d" aria-label={'Delete ' + c.title} onClick={() => ask({ title: 'Delete this chat?', text: c.title, ok: 'Delete', danger: true, run: () => remove(c) })}>Delete</button>
        </div>
      ))}</div>}
    </section>
  )
}

/** The way to a first chat: which model, its download, and the start. */
function Steps({ e }: { e: EngineSummary }) {
  const { overview } = useStore()
  const job = activeJobs(overview).find((j) => j.kind === 'model')
  const models = useGet<Models>('/models', job?.id)
  const here = models.data?.installed.find((m) => m.kind === 'main' && m.engine)
  const now = job ? 2 : here ? 3 : 1
  const step = (n: number, title: string, text: preact.ComponentChildren) => (
    <li class={n === now ? 'now' : n < now ? 'done' : ''} aria-current={n === now ? 'step' : undefined}><span class="n">{n}</span><b>{title}{n < now && <span class="vh"> (done)</span>}</b>{n === now && text}</li>
  )
  return (
    <section class="c hello" style={{ gap: '26px' }}>
      <div><h2>You can chat here soon</h2><p class="mut">Three steps, and this panel is ready on every page.</p></div>
      <ol class="steps">
        {step(1, 'Choose a model', <><span class="mut">halOS shows the ones that suit this machine.</span><a class="b p" href="#/models">See the models</a></>)}
        {step(2, 'Download it', job && <><span class="mut">{job.title}. {bytes(job.done)}{job.total ? ' of ' + bytes(job.total) : ''}. {left(job)}</span><Bar part={part(job)} label={job.title} /></>)}
        {step(3, 'Start it', here && <><span class="mut">{here.name} is on this machine. The first start can take several minutes.</span><Btn kind="p" busy="Starting" run={() => use(here, e)}>Start the model</Btn></>)}
      </ol>
    </section>
  )
}

/** Keeps a reply as a document under Artifacts. */
function Keep({ text }: { text: string }) {
  const [saved, setSaved] = useState('')
  if (saved === text) return <a class="b" href="#/chat/artifacts">Saved in Artifacts</a>
  return <Btn run={async () => {
    await post('/artifacts', { text })
    setSaved(text)
    say('Saved in Artifacts.' + (isAdmin() ? '' : ' The admins of this machine can see it there.'))
  }}>Save to Artifacts</Btn>
}

function Reply({ m, live, last, waking, again }: { m: Message; live: boolean; last: boolean; waking: string /* how long that takes */; again?: () => void }) {
  return (
    <div class="msg bot">
      <span class="vh">Reply: </span>
      {m.thinking && <details class="think"><summary>{live && !m.text ? 'Thinking' : 'Show the thinking'}{live && !m.text && <span class="spin" />}</summary><div>{m.thinking}</div></details>}
      {live && !m.text && !m.thinking && <p class="mut r"><span class="spin" />{waking ? `Waking the model. This takes ${waking}.` : 'Reading your message'}</p>}
      {m.text && <Markdown text={m.text} />}
      {m.error && <p class="err" role="alert">{m.error}</p>}
      {m.stopped && <p class="mut sm">You stopped this reply.</p>}
      {m.cut && <p class="mut sm">The reply reached its length limit. Ask the model to continue.</p>}
      {!live && <div class="r">
        {m.text && <Copy text={m.text} />}
        {m.text && !m.error && <Keep text={m.text} />}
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
    <section class="pn c" data-tour="chat">
      <h2>{starting ? 'The model is starting' : e?.state === 'failed' ? 'The model did not start' : e?.model ? 'The model is not running' : 'No model yet'}</h2>
      {e && (starting || (admin && e.state === 'failed')) && <Progress e={e} />}
      {starting ? <p class="mut">The chat opens here as soon as it is ready.</p>
        : !admin ? <p class="mut">Ask the person who manages this machine to {e?.model ? 'start it' : 'set one up'}. This page updates by itself.</p>
          : !e?.model ? <><p class="mut">To chat, you first choose a model and download it to this machine.</p><a class="b p" href="#/models">Choose a model</a></>
            : <><p class="mut">{e.model.name} is on this machine. It takes a few minutes to load after you start it.</p><div class="r"><Btn kind="p" busy="Starting" run={() => start(e)}>{e.state === 'failed' ? 'Try again' : 'Start ' + e.name}</Btn>{e.state === 'failed' && <a class="b" href={'#/engines/' + e.id + '/log'}>See the log</a>}</div></>}
    </section>
  )
}
