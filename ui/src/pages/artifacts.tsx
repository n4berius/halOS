// Artifacts: everything made in halOS, kept on the machine. Each person sees their own, and admins
// see everybody's.
import { makersFor } from '../pick'
import { useEffect, useRef, useState } from 'preact/hooks'
import { artifactFile, del, type Artifact, type Artifacts as Kept, type CreatedTally } from '../api'
import { ago, bytes, date, energy, plain, took } from '../format'
import { useMoney } from '../money'
import { ask, isAdmin, say, useGet, useStore } from '../store'
import { Markdown } from '../markdown'
import { Turn3d } from '../turn3d'
import { Empty, Wait } from '../ui'

const KINDS: [Artifact['kind'], string, string][] = [
  ['picture', 'Picture', 'Pictures'], ['music', 'Music', 'Music'], ['sound', 'Sound effect', 'Sound effects'], ['speech', 'Speech', 'Speech'], ['document', 'Document', 'Documents'], ['video', 'Video', 'Videos'], ['mesh', '3D model', '3D models'],
]
/** How many are shown at first, and how many more each time. */
const PAGE = 24

const fileName = (a: Artifact) => (a.title.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || a.kind) + '.' + a.ending
const kindName = (a: Artifact) => KINDS.find(([k]) => k === a.kind)![1]
const isSound = (a: Artifact) => a.kind === 'music' || a.kind === 'sound' || a.kind === 'speech'

const ICONS = {
  music: 'M12 3v10.6a4 4 0 1 0 2 3.4V7h4V3h-6Z',
  sound: 'M3 9v6h4l5 5V4L7 9H3Zm13.5 3a4.5 4.5 0 0 0-2.5-4v8a4.5 4.5 0 0 0 2.5-4ZM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6Z',
  speech: 'M12 2a3 3 0 0 0-3 3v6a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3ZM5 11a7 7 0 0 0 6 6.9V21h2v-3.1a7 7 0 0 0 6-6.9h-2a5 5 0 0 1-10 0H5Z',
  video: 'M4 5h12v5l5-3v10l-5-3v5H4Z',
  mesh: 'M12 2 3 7v10l9 5 9-5V7l-9-5Zm0 2.3L18.5 8 12 11.6 5.5 8 12 4.3ZM5 9.7l6 3.3v6.7l-6-3.3V9.7Zm8 10V13l6-3.3v6.7l-6 3.3Z',
  document: 'M6 2h8l6 6v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2Zm7 1.5V9h5.5L13 3.5ZM8 13v2h8v-2H8Zm0 4v2h8v-2H8Z',
}

/** A document's text. */
function Text({ id }: { id: string }) {
  const [text, setText] = useState<string | null>(null)
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let live = true
    setText(null); setFailed(false)
    fetch(artifactFile(id)).then(async (r) => {
      if (!r.ok) throw new Error()
      const t = await r.text()
      if (live) setText(t)
    }).catch(() => { if (live) setFailed(true) })
    return () => { live = false }
  }, [id])
  if (failed) return <p class="err" role="alert">halOS can’t open this document right now.</p>
  if (text === null) return <p class="mut">Loading</p>
  return <Markdown text={text} />
}

/** One artifact, beside the library or over the whole window. */
function Viewer({ a, by, close, remove }: { a: Artifact; by: string; close: () => void; remove: () => void }) {
  const [full, setFull] = useState(false)
  const { local } = useMoney()
  const shut = useRef<HTMLButtonElement>(null)
  const leave = useRef(close)
  leave.current = close
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    shut.current?.focus()
    // A question that is open takes Escape for itself.
    const key = (ev: KeyboardEvent) => { if (ev.key === 'Escape' && !document.querySelector('dialog[open]')) leave.current() }
    addEventListener('keydown', key)
    return () => { removeEventListener('keydown', key); before?.focus() }
  }, [])
  return (
    <aside class={'viewer' + (full ? ' full' : '')} aria-label={a.title}>
      <header class="r nw">
        <h2 class="grow clip" title={a.title}>{a.title}</h2>
        <button type="button" class="b wide" aria-pressed={full} onClick={() => setFull(!full)}>{full ? 'Smaller' : 'Full screen'}</button>
        <button type="button" class="b" ref={shut} onClick={close}>Close</button>
      </header>
      <div class="c shown">
        {a.kind === 'picture' && <img src={artifactFile(a.id)} alt={a.title} />}
        {a.kind === 'mesh' && <Turn3d url={artifactFile(a.id)} name={a.title} />}
        {a.kind === 'video' && <video controls preload="metadata" src={artifactFile(a.id)} aria-label={a.title} style={{ maxWidth: '100%' }} />}
        {isSound(a) && <audio controls preload="metadata" src={artifactFile(a.id)} aria-label={a.title} />}
        {a.kind === 'document' ? <Text id={a.id} /> : <p>{a.title}</p>}
      </div>
      <footer class="c">
        <span class="mut sm">{kindName(a)}{a.model && ' · ' + a.model} · {date(a.created)} · {bytes(a.size)}{by && ' · by ' + by}</span>
        {a.took && <dl class="own sm">
          <div><dt class="mut">Took</dt><dd>{took(a.took.seconds)}</dd></div>
          {a.took.kwh !== null && <div><dt class="mut">Electricity</dt><dd>about {energy(a.took.kwh)}{a.took.cost !== null && ' (' + local(a.took.cost) + ')'}</dd></div>}
          {a.took.detail && <div><dt class="mut">Details</dt><dd>{a.took.detail}</dd></div>}
        </dl>}
        <div class="r">
          <a class="b p" href={artifactFile(a.id)} download={fileName(a)}>Save</a>
          <button type="button" class="b d" onClick={remove}>Delete</button>
        </div>
      </footer>
    </aside>
  )
}

export function Artifacts() {
  const { session, overview } = useStore()
  const canDraw = !!makersFor(overview?.makers, 'pictures').length
  const admin = isAdmin()
  const me = session?.user?.name ?? ''
  const [kind, setKind] = useState('')
  const [who, setWho] = useState('')
  const [shown, setShown] = useState(PAGE)
  const [open, setOpen] = useState('')
  const own = useGet<CreatedTally>('/made/me', me, 30000).data
  const { data, error, reload } = useGet<Kept>('/artifacts' + (admin ? '?all=true' : ''), me, 15000)
  if (!data) return <Wait error={error} retry={reload} />
  const people = [...new Set(data.items.map((a) => a.owner))].sort()
  const kinds = KINDS.filter(([k]) => data.items.some((a) => a.kind === k))
  const items = data.items.filter((a) => (!kind || a.kind === kind) && (!who || a.owner === who))
  const one = data.items.find((a) => a.id === open)
  const by = (a: Artifact) => admin && a.owner !== me ? a.owner : ''
  const remove = (a: Artifact) => ask({
    title: 'Delete this ' + kindName(a).toLowerCase() + '?',
    text: (a.owner === me ? '' : a.owner + ' made it. ') + 'This cannot be undone.', ok: 'Delete', danger: true,
    run: async () => { await del('/artifacts/' + a.id); setOpen(''); say('Deleted'); reload() },
  })
  return (
    <>
      <p class="mut">What you make in halOS is kept here: pictures, 3D models, music, sound effects, speech, written-down recordings and the replies you save from Chat.{' '}
        {admin ? 'As an admin you also see what everyone else made.' : <b>The admins of this machine can see and delete what you make.</b>}</p>
      {data.full && <p class="err" role="alert">{data.full}</p>}
      {data.items.length === 0 && <Empty title="Nothing yet" icon="M6 3h8l4 4v14H6zM14 3v4h4"
        actions={<>{canDraw && <a class="b p" href="#/chat/pictures">Make a picture</a>}<a class={'b' + (canDraw ? '' : ' p')} href="#/chat">Open Chat</a></>}>
        <p class="mut">Make a picture or a sound, or press <b>Save to Artifacts</b> under a reply in Chat.</p></Empty>}
      {(kinds.length > 1 || people.length > 1) && <div class="r">
        {kinds.length > 1 && <label class="f grow">Show<select class="in" value={kind} onChange={(ev) => { setKind(ev.currentTarget.value); setShown(PAGE) }}>
          <option value="">Everything</option>
          {kinds.map(([k, , many]) => <option key={k} value={k}>{many}</option>)}
        </select></label>}
        {people.length > 1 && <label class="f grow">Made by<select class="in" value={who} onChange={(ev) => { setWho(ev.currentTarget.value); setShown(PAGE) }}>
          <option value="">Everyone</option>
          {people.map((p) => <option key={p} value={p}>{p === me ? 'You' : p}</option>)}
        </select></label>}
      </div>}
      {items.length > 0 && <div class="library">{items.slice(0, shown).map((a) => (
        <button key={a.id} type="button" class="tile" aria-current={open === a.id ? 'true' : undefined} onClick={() => setOpen(a.id)}>
          <span class="face">{a.kind === 'picture' ? <img src={artifactFile(a.id)} alt="" loading="lazy" />
            : <svg width="44" height="44" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d={ICONS[a.kind as keyof typeof ICONS]} /></svg>}</span>
          <span class="name">{a.title}</span>
          <span class="mut sm">{kindName(a)} · {ago(a.created)}{by(a) && ' · ' + by(a)}</span>
        </button>
      ))}</div>}
      {items.length > shown && <div class="r"><button type="button" class="b" onClick={() => setShown(shown + PAGE)}>Show more</button></div>}
      {own && own.made > 0 && <p class="mut sm">You made {plain(own.made, 'thing')} in the last 30 days{own.seconds > 0 && ': ' + took(own.seconds) + ' of this machine’s time'}{own.kwh !== null && ', about ' + energy(own.kwh) + ' of electricity'}.</p>}
      {data.used > 0 && <p class="mut sm">Yours take {bytes(data.used)} of the {bytes(data.limit)} each person has. They are kept encrypted on this machine, and settings backups leave them out.</p>}
      {one && <Viewer key={one.id} a={one} by={by(one)} close={() => setOpen('')} remove={() => remove(one)} />}
    </>
  )
}
