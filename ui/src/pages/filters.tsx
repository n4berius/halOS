// What both model lists are narrowed by. A new kind of model is a new value here, not a new tab.
import { useState } from 'preact/hooks'
import { gib, num } from '../format'

/** A model, as far as the filters and a row's columns care. */
export interface Facts {
  name: string
  family: string // the same model, whoever made it. Empty: halOS knows none
  maker: string
  engine: string // id, empty when no engine here runs it
  engines?: string[] // all that run it, when more than one can
  kinds: string[] // "Chat", "Reads images", "Long context", "Pictures", "Music", "Sound effects", "Read aloud", "Transcription"
  params?: number | null
  active?: number | null
  bytes: number | null // the download, or what it takes on the drive
  about?: boolean // the number of bytes is a likely one
  fit: 'fits' | 'tight' | 'too_big' | null
  removed: boolean
  words?: string // more that a search finds it by
}

export interface Filter { q: string; kind: string; params: string; size: string; maker: string; removed: '' | 'hide' | 'only'; fits: boolean }
export const NOTHING: Filter = { q: '', kind: '', params: '', size: '', maker: '', removed: '', fits: true }

const KINDS = ['Chat', 'Reads images', 'Long context', 'Pictures', 'Music', 'Sound effects', 'Read aloud', 'Transcription', 'NPU helper']
const PARAMS = ['Under 10B', '10B to 40B', '40B to 100B', 'Over 100B', 'Not stated']
const SIZES = ['Under 20 GB', '20 to 60 GB', 'Over 60 GB', 'Not stated']
const paramsOf = (p?: number | null) => PARAMS[!p ? 4 : p < 10 ? 0 : p <= 40 ? 1 : p <= 100 ? 2 : 3]
const sizeOf = (b: number | null) => SIZES[b === null ? 3 : b < 20e9 ? 0 : b <= 60e9 ? 1 : 2]

/** A tag has room for "Halogen", not for "Halogen Flash Server". */
export const short = (name: string) => name.replace(/( Flash)? Server$/, '')

export const enginesOf = (m: Pick<Facts, 'engine' | 'engines'>) => m.engines?.length ? m.engines : [m.engine]
/** The engine a model is listed under: the one asked for, when it can run it. */
export const under = (m: Pick<Facts, 'engine' | 'engines'>, asked: string) => asked && enginesOf(m).includes(asked) ? asked : m.engine

export const narrowed = (f: Filter, engine: string) => !!(f.q.trim() || f.kind || f.params || f.size || f.maker || f.removed || engine)

export function matches(m: Facts & { repo?: string }, f: Filter, engine: string) {
  const text = [m.name, m.repo ?? '', m.family, m.maker, m.words ?? ''].join(' ').toLowerCase()
  return (!engine || enginesOf(m).includes(engine)) && (!f.kind || m.kinds.includes(f.kind))
    && (!f.params || paramsOf(m.params) === f.params) && (!f.size || sizeOf(m.bytes) === f.size)
    && (!f.maker || m.maker === f.maker) && (f.removed !== 'hide' || !m.removed) && (f.removed !== 'only' || m.removed)
    && f.q.toLowerCase().split(/\s+/).every((w) => !w || text.includes(w))
}

export const Params = ({ m }: { m: Pick<Facts, 'params' | 'active'> }) => !m.params ? <span class="mut">–</span> : <>{num(m.params)}B{m.active ? <span class="mut sm"> ({num(m.active)}B active)</span> : null}</>
export const Size = ({ m }: { m: Pick<Facts, 'bytes' | 'about'> }) => m.bytes === null ? <span class="mut">–</span> : <>{m.about ? 'about ' : ''}{gib(m.bytes / 1e9)}</>

interface BarProps {
  all: Facts[]
  filter: Filter
  set: (f: Filter) => void
  engine: string
  setEngine: (id: string) => void
  engines: [string, string][]
  placeholder: string
  label: string
  fits?: boolean // offer "only what fits"
  submit?: { busy: boolean; run: () => void } // the box can also search further away
}

export function FilterBar({ all, filter: f, set, engine, setEngine, engines, placeholder, label, fits, submit }: BarProps) {
  const [open, setOpen] = useState(false)
  const has = <T,>(values: T[], v: T) => values.includes(v)
  const kinds = KINDS.filter((k) => f.kind === k || all.some((m) => m.kinds.includes(k)))
  const params = PARAMS.filter((p) => f.params === p || all.some((m) => paramsOf(m.params) === p))
  const sizes = SIZES.filter((s) => f.size === s || all.some((m) => sizeOf(m.bytes) === s))
  const makers = [...new Set([...all.map((m) => m.maker), f.maker].filter(Boolean))].sort((a, b) => a.localeCompare(b))
  const used = engines.filter(([id]) => id === engine || has(all.flatMap(enginesOf), id))
  const chosen = [engine, f.params, f.size, f.maker, f.removed].filter(Boolean).length
  const select = (name: string, value: string, options: [string, string][], change: (v: string) => void) => (
    <label class="sm">{name}<select class="in" value={value} onChange={(e) => change(e.currentTarget.value)}>{options.map(([v, t]) => <option key={v} value={v}>{t}</option>)}</select></label>
  )
  const any = (list: string[]): [string, string][] => [['', 'Any'], ...list.map((x): [string, string] => [x, x])]
  return (
    <section class="pn c tight" role="search">
      <form class="r" onSubmit={(e) => { e.preventDefault(); submit?.run() }}>
        <input class="in grow" style={{ width: 'auto' }} type="search" aria-label={label} placeholder={placeholder} value={f.q} onInput={(e) => set({ ...f, q: e.currentTarget.value })} />
        {submit && <button class="b p" disabled={submit.busy || !f.q.trim()}>{submit.busy && <span class="spin" />}{submit.busy ? 'Searching' : 'Search'}</button>}
        <button type="button" class="b fbtn" aria-expanded={open} onClick={() => setOpen(!open)}>Filters{chosen > 0 && <span class="ch in2">{chosen}</span>}</button>
      </form>
      {kinds.length > 1 && <div class="r" role="group" aria-label="What it does">{['', ...kinds].map((k) => <button key={k} type="button" class="pill" aria-pressed={f.kind === k} onClick={() => set({ ...f, kind: k })}>{k || 'All'}</button>)}</div>}
      <div class={'filters' + (open ? ' open' : '')}>
        {select('Engine', engine, [['', 'Any'], ...used], setEngine)}
        {select('Parameters', f.params, any(params), (v) => set({ ...f, params: v }))}
        {select('Download size', f.size, any(sizes), (v) => set({ ...f, size: v }))}
        {select('Maker', f.maker, any(makers), (v) => set({ ...f, maker: v }))}
        {select('Refusals removed (uncensored)', f.removed, [['', 'Show'], ['hide', 'Hide'], ['only', 'Only these']], (v) => set({ ...f, removed: v as Filter['removed'] }))}
        {fits && <label class="radio"><input type="checkbox" checked={f.fits} onChange={(e) => set({ ...f, fits: e.currentTarget.checked })} /><span>Only what fits this machine</span></label>}
        {narrowed(f, engine) && <button type="button" class="b link" onClick={() => { set({ ...NOTHING, fits: f.fits }); setEngine('') }}>Clear filters</button>}
      </div>
    </section>
  )
}

export type Group = 'engine' | 'model'
export const GroupBy = ({ now, set }: { now: Group; set: (g: Group) => void }) => (
  <div class="r" role="group" aria-label="Group by"><span class="mut sm">Group by</span>{([['engine', 'Engine'], ['model', 'Model']] as const).map(([k, t]) => <button key={k} type="button" class="pill" aria-pressed={now === k} onClick={() => set(k)}>{t}</button>)}</div>
)
