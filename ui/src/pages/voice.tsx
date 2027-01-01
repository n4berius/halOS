// Talking with the chat model, in place of the box to type in.
import { useEffect, useReducer, useRef, useState } from 'preact/hooks'
import { post, type AudioModel, type AudioModels, type Maker } from '../api'
import { Ico, Menu, P } from '../composer'
import { makersFor } from '../pick'
import { go, isAdmin, refresh, signedOut, useGet, useStore } from '../store'
import { Btn } from '../ui'
import { Session } from '../voice-session'
import { Terms } from './sounds'
import { asWav, canRecord } from './voices'
import type { Spoken } from './chat'

// A browser plays sound by itself only after a press. The press that opens voice makes this ready.
let sound: HTMLAudioElement | undefined
let context: AudioContext | undefined
export function unlock() {
  if (!canRecord()) return
  sound ??= new Audio()
  // The shortest silent WAV there is.
  sound.src = 'data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQAAAAA='
  void sound.play().catch(() => {})
  if (!context || context.state === 'closed') context = new AudioContext()
}

interface Props { send: (text: string, spoken: Spoken) => Promise<void>; stop: () => void; chat: number; model: string; close: () => void }

/** The speech models of audio.cpp, which stay loaded together beside the chat model. */
const own = (all: Maker[] | undefined, job: Maker['job']) => makersFor(all, job).filter((m) => m.engine === 'audio')

export function Voice(p: Props) {
  const { overview } = useStore()
  const voice = own(overview?.makers, 'speak')[0]
  const ears = own(overview?.makers, 'transcribe')[0]
  const ready = !!(voice && ears)
  // After a download, the microphone opens on a press, not by itself.
  const waited = useRef(!ready)
  const [started, setStarted] = useState(false)
  if (!canRecord()) return <Panel title={window.isSecureContext ? 'This browser can’t record' : 'The microphone needs a secure address'}
    about={window.isSecureContext ? 'Use a current browser to talk with the model.' : 'Browsers only let a page listen over https. This page came over plain http, so live voice can’t start here.' + (isAdmin() ? '' : ' Ask an admin to turn on HTTPS.')}>
    {!window.isSecureContext && isAdmin() && <button type="button" class="b p" onClick={() => go('/settings/https')}>Set up HTTPS</button>}
    <button type="button" class="b" onClick={p.close}>Back to typing</button>
  </Panel>
  if (!ready) return <Setup close={p.close} />
  if (waited.current && !started) return <Panel title="Live voice is ready" about="Both speech models are here.">
    <button type="button" class="b p" onClick={() => { unlock(); setStarted(true) }}>Start talking</button>
    <button type="button" class="b" onClick={p.close}>Back to typing</button>
  </Panel>
  return <Talking {...p} voice={voice} ears={ears} />
}

const Panel = ({ title, about, children }: { title: string; about: string; children: preact.ComponentChildren }) => (
  <div class="ask"><div class="voicebar col">
    <b>{title}</b>
    <p class="mut sm">{about}</p>
    <div class="r">{children}</div>
  </div></div>
)

/** An admin downloads what is missing. */
function Setup({ close }: { close: () => void }) {
  if (!isAdmin()) return <Panel title="Live voice needs two small speech models" about="One writes down what you say, one reads the answer aloud. Ask an admin to download them under Chat, Speech.">
    <button type="button" class="b" onClick={close}>Back to typing</button>
  </Panel>
  return <Downloads close={close} />
}

function Downloads({ close }: { close: () => void }) {
  const { overview } = useStore()
  const jobs = overview?.jobs.filter((j) => j.kind === 'model').map((j) => j.id + j.state).join()
  const { data, error, reload } = useGet<AudioModels>('/audio', jobs + '|' + overview?.audio.length)
  const [terms, setTerms] = useState<AudioModel | null>(null)
  const reads = data?.models.find((m) => m.makes === 'Read aloud')
  const writes = data?.models.find((m) => m.makes === 'Transcription' && m.state !== 'available') ?? data?.models.find((m) => m.makes === 'Transcription')
  const needed = [writes, reads].filter((m): m is AudioModel => !!m && m.state !== 'installed')
  const get = async () => {
    for (const m of needed) if (m.state !== 'downloading') await post('/audio/' + m.id + '/download')
    await refresh(); reload()
  }
  const busy = needed.length > 0 && needed.every((m) => m.state === 'downloading')
  return (
    <>
      <Panel title="Live voice needs two small speech models" about={error || 'One writes down what you say, one reads the answer aloud. Your chat model stays loaded.'}>
        {busy ? <a class="b p" href="#/models/downloads">See the downloads</a>
          : needed.length > 0 && <Btn busy="Starting" run={async () => { if (reads && needed.includes(reads) && reads.terms) setTerms(reads); else await get() }}>{needed.length > 1 ? 'Download both' : 'Download ' + needed[0].name}</Btn>}
        <button type="button" class="b" onClick={close}>Not now</button>
      </Panel>
      {terms && <Terms model={terms} close={() => setTerms(null)} then={get} />}
    </>
  )
}

const reason = (answer: any, status: number) => (typeof answer?.error === 'string' ? answer.error : answer?.error?.message) || 'Nothing came back (' + status + ').'

async function ask(path: string, body: BodyInit, type?: string) {
  // x-halos-live: part of the chat, so halOS doesn't keep it on its own under Artifacts.
  const r = await fetch(path, { method: 'POST', body, headers: { 'x-halos': '1', 'x-halos-live': '1', ...(type && { 'content-type': type }) } })
  if (r.status === 401) signedOut()
  return r
}

const CHOSEN = 'voice'

function Talking({ send, stop, chat, model, close, voice, ears }: Props & { voice: Maker; ears: Maker }) {
  const [, tick] = useReducer((n: number) => n + 1, 0)
  const field = voice.fields?.find((f) => f.key === 'voice')
  const voices = (field?.choices ?? []) as [string, string][]
  const [chosen, choose] = useState(() => { try { return localStorage.getItem(CHOSEN) ?? '' } catch { return '' } })
  const name = voices.find(([id]) => id === chosen) ?? voices[0]
  // The session lives as long as the bar does, and asks for what is current then.
  const now = useRef({ send, stop, voice, ears, id: name?.[0] })
  now.current = { send, stop, voice, ears, id: name?.[0] }
  const session = useRef<Session | null>(null)
  useEffect(() => {
    sound ??= new Audio()
    if (!context || context.state === 'closed') context = new AudioContext()
    const s = new Session({
      write: async (recording) => {
        const form = new FormData()
        form.append('model', now.current.ears.id)
        form.append('file', await asWav(new File([recording], 'said')))
        const r = await ask('/v1/audio/transcriptions', form)
        const answer = await r.json().catch(() => null)
        if (typeof answer?.text !== 'string') throw new Error(reason(answer, r.status))
        return answer.text
      },
      read: async (input) => {
        const m = now.current.voice
        const languages = m.fields?.find((f) => f.key === 'language')?.choices as string[] | undefined
        const mine = (navigator.language || 'en').slice(0, 2)
        const r = await ask('/v1/audio/speech', JSON.stringify({ model: m.id, input, voice: now.current.id, language: languages?.includes(mine) ? mine : 'en', response_format: 'wav' }), 'application/json')
        if (!r.ok) throw new Error(reason(await r.json().catch(() => null), r.status))
        return r.blob()
      },
      send: (text, heard) => now.current.send(text, heard),
      stop: () => now.current.stop(),
      changed: () => tick(undefined as never),
    }, sound, context)
    session.current = s
    void s.start()
    return () => { s.end(); close() }
  }, [])
  useEffect(() => session.current?.leave(), [chat])
  const s = session.current
  const phase = s?.phase ?? 'starting'
  const [title, hint] = s?.muted ? ['Muted', 'Press the microphone to go on']
    : phase === 'starting' ? ['Starting', 'Allow the microphone if the browser asks']
      : phase === 'listening' ? ['Listening', 'Pause when you are done']
        : phase === 'writing' ? ['Writing it down', 'One moment']
          : phase === 'answering' ? ['Answering', 'Start talking to interrupt']
            : ['Live voice stopped', '']
  const level = s?.muted ? 0 : s?.level ?? 0
  return (
    <div class="ask">
      {s?.note && <p class="note wa sm" role="alert">{s.note}</p>}
      <div class="voicebar">
        <div class="r nw">
          <span class={'vlevel' + (phase === 'answering' ? ' out' : '')} aria-hidden="true">{[0.4, 0.7, 1, 0.55, 0.85, 0.5, 0.3].map((w, i) => <i key={i} style={{ height: 6 + Math.round(24 * w * level) + 'px' }} />)}</span>
          <span class="fill" role="status"><b>{title}</b><div class="mut sm">{hint}</div></span>
        </div>
        <div class="r nw vbtns">
          {name && <Menu name="Choose the voice" label={<>Voice: {name[1]} <Ico d={P.down} s={14} /></>}>
            {voices.map(([id, label]) => <button key={id} type="button" onClick={() => { choose(id); try { localStorage.setItem(CHOSEN, id) } catch { /* private window */ } }}><span class="fill">{label}</span>{id === name[0] && '✓'}</button>)}
          </Menu>}
          <span class="sp" />
          {phase === 'answering' && <button type="button" class="b" onClick={() => s?.hush()}>Stop</button>}
          {phase !== 'failed' && <button type="button" class={'cbtn icon' + (s?.muted ? ' off' : '')} aria-label="Mute" aria-pressed={!!s?.muted} title={s?.muted ? 'Unmute' : 'Mute'} onClick={() => s?.mute()}><Ico d={P.mic} s={18} /></button>}
          <button type="button" class="b d" onClick={close}>End</button>
        </div>
      </div>
      <div class="under"><span class="mut sm">{model} · typing still works after End</span></div>
    </div>
  )
}
