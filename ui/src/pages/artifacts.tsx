// Artifacts: everything made in halOS, kept on the machine. Each person sees their own, and admins
// see everybody's.
import { useState } from 'preact/hooks'
import { artifactFile, del, type Artifact, type Artifacts as Kept } from '../api'
import { ago, bytes, date } from '../format'
import { ask, isAdmin, say, useGet, useStore } from '../store'
import { Wait } from '../ui'

const KINDS: [Artifact['kind'], string, string][] = [
  ['picture', 'Picture', 'Pictures'], ['music', 'Music', 'Music'], ['sound', 'Sound effect', 'Sound effects'], ['document', 'Document', 'Documents'],
]
/** How many are shown at first, and how many more each time. */
const PAGE = 24

const fileName = (a: Artifact) => (a.title.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-+|-+$/g, '').slice(0, 40) || a.kind) + '.' + a.ending

/** A document's text, read when it is opened. */
function Text({ id }: { id: string }) {
  const [text, setText] = useState<string | null>(null)
  const read = async () => {
    if (text !== null) return
    const r = await fetch(artifactFile(id)).catch(() => null)
    setText(r?.ok ? await r.text() : 'halOS can’t open this document right now.')
  }
  return (
    <details class="think" onToggle={(ev) => { if (ev.currentTarget.open) read() }}>
      <summary>Read it</summary>
      <div class="doc">{text ?? 'Loading'}</div>
    </details>
  )
}

export function Artifacts() {
  const { session } = useStore()
  const admin = isAdmin()
  const me = session?.user?.name ?? ''
  const [kind, setKind] = useState('')
  const [who, setWho] = useState('')
  const [shown, setShown] = useState(PAGE)
  const [zoom, setZoom] = useState('')
  const { data, error, reload } = useGet<Kept>('/artifacts' + (admin ? '?all=true' : ''), me, 15000)
  if (!data) return <Wait error={error} retry={reload} />
  const people = [...new Set(data.items.map((a) => a.owner))].sort()
  const kinds = KINDS.filter(([k]) => data.items.some((a) => a.kind === k))
  const items = data.items.filter((a) => (!kind || a.kind === kind) && (!who || a.owner === who))
  const remove = (a: Artifact) => ask({
    title: 'Delete this ' + KINDS.find(([k]) => k === a.kind)![1].toLowerCase() + '?',
    text: (a.owner === me ? '' : a.owner + ' made it. ') + 'This cannot be undone.', ok: 'Delete', danger: true,
    run: async () => { await del('/artifacts/' + a.id); say('Deleted'); reload() },
  })
  return (
    <>
      <p class="mut">What you make in halOS is kept here: pictures, music, sound effects and the replies you save from Chat.{' '}
        {admin ? 'As an admin you also see what everyone else made.' : <b>The admins of this machine can see and delete what you make.</b>}</p>
      {data.full && <p class="err" role="alert">{data.full}</p>}
      {data.items.length === 0 && <section class="pn c"><h2>Nothing yet</h2><p class="mut">Make a picture or a sound, or press <b>Save to Artifacts</b> under a reply in Chat.</p></section>}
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
      {items.length > 0 && <section class="pn c">
        <div class="gallery">{items.slice(0, shown).map((a) => (
          <figure key={a.id} class={'c' + (zoom === a.id ? ' big' : '')}>
            {a.kind === 'picture' && <button type="button" class="view" aria-pressed={zoom === a.id} title={zoom === a.id ? 'Smaller' : 'Larger'} onClick={() => setZoom(zoom === a.id ? '' : a.id)}><img src={artifactFile(a.id)} alt={a.title} loading="lazy" /></button>}
            <figcaption class="c">
              <b class="clip" title={a.title}>{a.title}</b>
              <span class="mut sm">{KINDS.find(([k]) => k === a.kind)![1]}{a.model && ' · ' + a.model} · <span title={date(a.created)}>{ago(a.created)}</span>{admin && a.owner !== me && ' · by ' + a.owner}</span>
            </figcaption>
            {(a.kind === 'music' || a.kind === 'sound') && <audio controls preload="metadata" src={artifactFile(a.id)} aria-label={a.title} />}
            {a.kind === 'document' && <Text id={a.id} />}
            <div class="r">
              <a class="b p" href={artifactFile(a.id)} download={fileName(a)}>Save</a>
              <button type="button" class="b d" aria-label={'Delete ' + a.title} onClick={() => remove(a)}>Delete</button>
            </div>
          </figure>
        ))}</div>
        {items.length > shown && <div class="r"><button type="button" class="b" onClick={() => setShown(shown + PAGE)}>Show more</button></div>}
      </section>}
      {data.used > 0 && <p class="mut sm">Yours take {bytes(data.used)} of the {bytes(data.limit)} each person has. They are kept encrypted on this machine, and settings backups leave them out.</p>}
    </>
  )
}
