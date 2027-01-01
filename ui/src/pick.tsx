// Making something: choose the engine, then one of its models, then that model's options. halOS says
// which models are ready and what they take (crates/halosd/src/addons/makes.json), so a page knows the job
// it is for and no engine.
import type { ComponentChildren } from 'preact'
import type { Maker, MakerField } from './api'

export const makersFor = (all: Maker[] | undefined, ...jobs: Maker['job'][]) => (all ?? []).filter((m) => jobs.includes(m.job))

/** What a page remembers: the engine and the model chosen, and each model's options. */
export interface Picked { engine: string; model: string; values: Record<string, Record<string, string | number>> }
export const nothingPicked = (): Picked => ({ engine: '', model: '', values: {} })

/** The one in use. Without a choice it is the first that is ready. */
export const current = (all: Maker[], p: Picked) =>
  all.find((m) => m.engine === p.engine && m.id === p.model) ?? all.find((m) => m.engine === p.engine) ?? all[0]

const engineName = (m: Maker) => m.how === 'npu' ? m.engine_name + ', on the NPU' : m.how === 'instead' ? m.engine_name + ', instead of chat' : m.engine_name

/** `note`: what a page says about the model itself, in place of the usual line. */
export function Picker({ all, now, set, note }: { all: Maker[]; now: Maker; set: (engine: string, model: string) => void; note?: ComponentChildren }) {
  const engines = all.filter((m, i) => all.findIndex((x) => x.engine === m.engine) === i)
  return (
    <>
      <div class="r">
        <label class="f grow">Engine<select class="in" value={now.engine} onChange={(ev) => set(ev.currentTarget.value, '')}>
          {engines.map((m) => <option key={m.engine} value={m.engine}>{engineName(m)}</option>)}
        </select></label>
        <label class="f grow">Model<select class="in" value={now.id} onChange={(ev) => set(now.engine, ev.currentTarget.value)}>
          {all.filter((m) => m.engine === now.engine).map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}
        </select></label>
      </div>
      {note ?? (now.how === 'instead'
        ? <p class="note wa">{now.engine_name} makes this one, so chat waits until an admin switches back to a chat model.</p>
        : <p class="mut sm">{now.how === 'npu' ? 'Runs on the NPU beside your chat model, so chat goes on. New, and not yet tried on real hardware.' : 'Runs beside your chat model, so chat goes on.'}</p>)}
    </>
  )
}

const names = new Intl.DisplayNames(['en'], { type: 'language' })
const own = (navigator.language || 'en').slice(0, 2)
const startsAt = (f: MakerField) => f.kind === 'language' && f.choices?.includes(own) ? own : f.default ?? ''
const key = (m: Maker) => m.engine + '/' + m.id

export const valueOf = (p: Picked, m: Maker, f: MakerField) => p.values[key(m)]?.[f.key] ?? startsAt(f)
export const withValue = (p: Picked, m: Maker, f: MakerField, v: string | number): Picked['values'] => ({ ...p.values, [key(m)]: { ...p.values[key(m)], [f.key]: v } })

/** The options of the model in use. The long ones have a line each, the others share one. */
export function Fields({ p, m, set, wide }: { p: Picked; m: Maker; set: (values: Picked['values']) => void; wide: boolean }) {
  const fields = (m.fields ?? []).filter((f) => f.kind !== 'fixed' && (f.kind === 'long' || f.kind === 'text') === wide)
  const one = (f: MakerField) => {
    const value = valueOf(p, m, f)
    const put = (v: string | number) => set(withValue(p, m, f, v))
    const choices: [string | number, string][] = f.kind === 'language' ? (f.choices as string[]).map((l) => [l, names.of(l) ?? l]) : f.choices as [string | number, string][]
    return (
      <label key={key(m) + f.key} class={wide ? 'f' : 'f grow'}>{f.label}
        {f.kind === 'long' ? <textarea class="in" rows={4} maxLength={f.max} placeholder={f.placeholder} value={String(value)} onInput={(ev) => put(ev.currentTarget.value)} />
          : f.kind === 'text' ? <input class="in" maxLength={f.max} placeholder={f.placeholder} value={String(value)} onInput={(ev) => put(ev.currentTarget.value)} />
            : f.kind === 'number' ? <input class="in" type="number" inputMode="numeric" min={f.min} max={f.max} placeholder={f.placeholder} value={String(value)} onInput={(ev) => put(ev.currentTarget.value)} />
              : <select class="in" value={String(value)} onChange={(ev) => put(choices.find(([v]) => String(v) === ev.currentTarget.value)![0])}>
                {choices.map(([v, label]) => <option key={v} value={String(v)}>{label}</option>)}
              </select>}
      </label>
    )
  }
  if (!fields.length) return null
  return wide ? <>{fields.map(one)}</> : <div class="r">{fields.map(one)}</div>
}

/** The request for what was typed, with the options where the model takes them. */
export function bodyOf(p: Picked, m: Maker, input: string) {
  const body: Record<string, unknown> = { model: m.id, input }
  const options: Record<string, unknown> = {}
  for (const f of m.fields ?? []) {
    let v = valueOf(p, m, f)
    if (typeof v === 'string') v = v.trim()
    if (f.into === 'input') {
      const n = Math.round(Number(v))
      if (n > 0) body.input += f.after!.replace('{}', String(n))
    } else if (v !== '' || f.always) (f.into === 'options' ? options : body)[f.key] = v
  }
  if (Object.keys(options).length) body.options = options
  return body
}

/** What tells halOS to ask a small model on the NPU. */
// A recording for a package goes by the engine too: halOS keeps the words, as for one on the NPU.
// `audio` is audio.cpp, which isn't asked this way.
export const headersFor = (m: Maker): Record<string, string> => m.how === 'npu' || (m.job === 'transcribe' && m.engine !== 'audio') ? { 'x-halos-engine': m.engine } : {}

