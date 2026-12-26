import { useState } from 'preact/hooks'
import { get, post, put, type Limit, type Limits, type Plans, type Size, type Unit, type UsedLimit } from '../api'
import { moment, num, tokens } from '../format'
import { isAdmin, say, useGet } from '../store'
import { Bar, Btn, Chip, Form, Wait } from '../ui'

const DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday']
const EVERY: [Limit['every'], string][] = [['week', 'Every week (recommended)'], ['day', 'Every day'], ['month', 'Every month'], ['total', 'Never']]
const HERE = Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
const CREDIT = 1e6 // amounts of credits are in millionths

const amount = (n: number, unit: Unit) => (unit === 'credits' ? num(n / CREDIT, 2) : tokens(n))
const written = (n: number | null | undefined, unit: Unit) => (n ? String(unit === 'credits' ? n / CREDIT : n) : '')
const read = (text: string, unit: Unit) => (Number(text) ? Math.round(Number(text) * (unit === 'credits' ? CREDIT : 1)) : null)

/** What the fields hold. The choice is '' for none, 'custom', or 'preset:' and its name. */
export interface LimitForm { choice: string; unit: Unit; every: Limit['every']; most: string; five: string }
export const toForm = (l: Limit | null | undefined): LimitForm => ({
  choice: !l ? '' : l.preset ? 'preset:' + l.preset : 'custom', unit: l?.unit ?? 'tokens', every: l?.every ?? 'week', most: written(l?.most, l?.unit ?? 'tokens'), five: written(l?.five_hours, l?.unit ?? 'tokens'),
})
export async function fromForm(f: LimitForm): Promise<Partial<Limit> | null> {
  if (!f.choice) return null
  // Weeks start where the first admin who sets a limit is, until somebody chooses otherwise.
  if (isAdmin()) {
    const { plans } = await get<Limits>('/limits')
    if (!plans.zone) await put('/limits', { ...plans, zone: HERE })
  }
  if (f.choice !== 'custom') return { preset: f.choice.slice('preset:'.length) }
  return { unit: f.unit, most: read(f.most, f.unit) ?? 0, every: f.every, five_hours: read(f.five, f.unit), preset: null }
}

function Amount({ label, unit, value, set, max, help, required }: { label: string; unit: Unit; value: string; set: (v: string) => void; max?: string; help?: string; required?: boolean }) {
  const least = unit === 'credits' ? 0.01 : 1
  return <label class="f">{label}<input class="in" type="number" inputMode="decimal" required={required} min={least} max={Number(max) || (unit === 'credits' ? 1e9 : 1e15)} step={unit === 'credits' ? 'any' : 1} value={value} onInput={(e) => set(e.currentTarget.value)} />{help && <span class="mut sm">{help}</span>}</label>
}

/** What a credit is, with the model that runs as the example. */
function Credits({ model }: { model: Limits['model'] }) {
  const { input, output } = model.price
  return <span class="mut sm">Credits only measure use. Nobody pays anything. One credit is one US dollar at the model’s price{model.name && input > 0 && output > 0 && <>: with {model.name}, about {tokens(CREDIT / input)} tokens read or {tokens(CREDIT / output)} written</>}.{model.name && !model.known && ' This model has no public price, so halOS takes a usual one.'}</span>
}

export function LimitFields({ form, set, help }: { form: LimitForm; set: (f: LimitForm) => void; help: string }) {
  const { data } = useGet<Limits>('/limits')
  const plans = data?.plans
  const n = Number(form.most)
  const names = plans?.presets.map((p) => p.name) ?? (form.choice.startsWith('preset:') ? [form.choice.slice('preset:'.length)] : [])
  const holds = (name: string) => {
    const size = plans?.presets.find((p) => p.name === name)?.[plans.unit]
    return size && plans ? `: ${amount(size.week, plans.unit)} ${plans.unit} a week${size.five_hours ? `, ${amount(size.five_hours, plans.unit)} in 5 hours` : ''}` : ''
  }
  return <>
    <label class="f">Limit<select class="in" value={form.choice} onChange={(e) => set({ ...form, choice: e.currentTarget.value })}>
      <option value="">No limit</option>
      {names.map((name) => <option key={name} value={'preset:' + name}>{name}{holds(name)}</option>)}
      <option value="custom">Custom</option>
    </select><span class="mut sm">{help}</span></label>
    {form.choice === 'custom' && <>
      <label class="f">Count<select class="in" value={form.unit} onChange={(e) => set({ ...form, unit: e.currentTarget.value as Unit, most: '', five: '' })}><option value="tokens">Tokens</option><option value="credits">Credits in US dollars</option></select>
        {form.unit === 'credits' ? data && <Credits model={data.model} /> : <span class="mut sm">Input and output together. A chat counts from its start again with every message.</span>}</label>
      <label class="f">Starts again<select class="in" value={form.every} onChange={(e) => set({ ...form, every: e.currentTarget.value as Limit['every'] })}>{EVERY.map(([v, name]) => <option key={v} value={v}>{name}</option>)}</select>
        {form.every === 'week' && plans && <span class="mut sm">On {DAYS[plans.day]} at midnight, {(plans.zone ?? (isAdmin() ? HERE : 'UTC')).replaceAll('_', ' ')} time.{isAdmin() && ' The day is under Users and keys, Limits.'}</span>}</label>
      <Amount label={'Most ' + form.unit} unit={form.unit} value={form.most} set={(most) => set({ ...form, most })} required help={form.unit === 'tokens' && n >= 1 ? `${tokens(n)} tokens, about ${tokens(Math.round(n * 0.75))} words.` : undefined} />
      <Amount label={'Most ' + form.unit + ' in 5 hours (optional)'} unit={form.unit} value={form.five} set={(five) => set({ ...form, five })} max={form.most} help="So that nobody uses it all at once. The 5 hours begin with the first request." />
    </>}
  </>
}

function Use({ used, most, unit, when, again }: { used: number; most: number; unit: Unit; when: string; again: number | null }) {
  const part = used / most
  return (
    <div class="c" style={{ gap: '4px' }}>
      <span class="sm">{amount(used, unit)} of {amount(most, unit)}{unit === 'credits' && ' credits'} {when}</span>
      <Bar part={Math.min(1, part)} label={'Used ' + when} />
      {(part >= 1 || again) && <span>{part >= 1 && <Chip kind="er">Used up</Chip>}{again && <span class="mut sm">{part >= 1 && ' '}Starts again {moment(again)}</span>}</span>}
    </div>
  )
}

const WHEN = { day: 'today', week: 'this week', month: 'this month', total: 'in total' }
/** How much of a limit is used, and when it starts again. */
export function LimitUse({ limit: l }: { limit: UsedLimit | null }) {
  if (!l) return <span class="mut">None</span>
  return (
    <div class="c" style={{ gap: '8px', minWidth: '150px' }}>
      {l.preset && <b>{l.preset}</b>}
      <Use used={l.used} most={l.most} unit={l.unit} when={WHEN[l.every]} again={l.resets} />
      {/* A used-up week leaves nothing for the 5 hours. */}
      {l.five && l.five_hours && l.used < l.most && <Use used={l.five.used} most={l.five_hours} unit={l.unit} when="in 5 hours" again={l.five.resets} />}
    </div>
  )
}

/** How much is used, from 0 to 1, of the week or of the 5 hours: whichever is further along. */
const part = (l: UsedLimit) => Math.max(l.used / l.most, l.five && l.five_hours ? l.five.used / l.five_hours : 0)
const NEAR = 0.8

/** A warning before the limit is used up, and the way to ask for more. `id`: a key's, or else it is the account's. */
export function Near({ limit: l, id, name, asked }: { limit: UsedLimit | null | undefined; id?: string; name?: string; asked: () => void }) {
  if (!l || part(l) < NEAR) return null
  const week = l.used / l.most >= Math.min(1, part(l)), up = part(l) >= 1
  const again = week ? l.resets : l.five?.resets
  return (
    <div class="note wa r" role="status" style={{ marginBottom: '8px' }}>
      <span class="grow">{up ? 'You have used all' : `You have used ${Math.floor(part(l) * 100)}%`} of {name ? `the limit of ${name}` : 'your limit'} {week ? WHEN[l.every] : 'for these 5 hours'}.{again ? ` It starts again ${moment(again)}.` : ''}
        {l.asked === 'waiting' && ' You asked for more. An admin has to say yes.'}{l.asked === 'no' && ' An admin said no to more.'}</span>
      {!isAdmin() && !l.asked && <Btn label={'Ask for more' + (name ? ' for ' + name : '')} run={async () => { await post('/usage/ask', id ? { key: id } : {}); asked(); say('Your admin sees that you ask for more') }}>Ask for more</Btn>}
    </div>
  )
}

/** The same for the chat. */
export function MyLimit({ busy }: { busy: boolean }) {
  const { data, reload } = useGet<{ limit: UsedLimit | null }>('/usage/me', String(busy), 30000)
  return <Near limit={data?.limit} asked={reload} />
}

export function Presets() {
  const { data, error, reload } = useGet<Limits>('/limits')
  return data ? <><Edit limits={data} saved={reload} /><p class="mut">Credits are counted at <a href="#/reporting/costs">each model’s price</a>.</p></> : <Wait error={error} retry={reload} />
}

type Row = Record<Unit, { week: string; five: string }>
function Edit({ limits, saved }: { limits: Limits; saved: () => void }) {
  const { plans, model } = limits
  const [unit, setUnit] = useState(plans.unit)
  const [day, setDay] = useState(plans.day)
  const [zone, setZone] = useState(plans.zone ?? HERE)
  const [priority, setPriority] = useState(plans.priority)
  const text = (s: Size, u: Unit) => ({ week: written(s.week, u), five: written(s.five_hours, u) })
  const [rows, setRows] = useState<Row[]>(plans.presets.map((p) => ({ tokens: text(p.tokens, 'tokens'), credits: text(p.credits, 'credits') })))
  const zones = [...new Set([zone, HERE, 'UTC', ...(Intl.supportedValuesOf?.('timeZone') ?? [])])]
  const size = (r: Row, u: Unit): Size => ({ week: read(r[u].week, u) ?? 0, five_hours: read(r[u].five, u) })
  // Zeros are hard to count. Credits have few.
  const said = (n: string) => unit === 'tokens' && Number(n) >= 1 && tokens(Number(n)) + ' tokens'
  const change = (i: number, part: Partial<Row[Unit]>) => setRows(rows.map((r, at) => (at === i ? { ...r, [unit]: { ...r[unit], ...part } } : r)))
  return (
    <section class="pn c">
      <h2>Presets</h2>
      <p class="mut">Ready-made limits to give to a person or a key. A change here reaches everybody who has the preset right away. The week always wins: once it is used up, new 5 hours give nothing more.</p>
      <Form ok="Save" busy="Saving" run={async () => {
        const all: Plans = { unit, day, zone, priority, presets: plans.presets.map((p, i) => ({ name: p.name, tokens: size(rows[i], 'tokens'), credits: size(rows[i], 'credits') })) }
        await put('/limits', all)
        say('Saved')
        saved()
      }}>
        <label class="f">Count<select class="in" value={unit} onChange={(e) => setUnit(e.currentTarget.value as Unit)}><option value="tokens">Tokens</option><option value="credits">Credits in US dollars</option></select>
          {unit === 'credits' ? <Credits model={model} /> : <span class="mut sm">Input and output together.</span>}</label>
        <div class="g3 four">{plans.presets.map((p, i) => (
          <fieldset class="pn c sets" key={p.name + unit}><legend class="vh">{p.name}</legend><h3 aria-hidden="true">{p.name}</h3>
            <Amount label="A week" unit={unit} required value={rows[i][unit].week} set={(week) => change(i, { week })} help={said(rows[i][unit].week) || undefined} />
            <Amount label="In 5 hours (optional)" unit={unit} value={rows[i][unit].five} set={(five) => change(i, { five })} max={rows[i][unit].week} help={rows[i][unit].five ? said(rows[i][unit].five) || undefined : 'No limit'} />
          </fieldset>
        ))}</div>
        <label class="radio"><input type="checkbox" checked={priority} onChange={(e) => setPriority(e.currentTarget.checked)} /><span>Higher presets go first when the machine is busy<span class="mut sm" style={{ display: 'block' }}>Each step up is worth a minute of waiting, so nobody waits forever. People without a limit go like Max, those with a custom limit like Standard.</span></span></label>
        <h2>Start of the week</h2>
        <p class="mut">For every weekly limit, with and without a preset. It starts again at midnight.</p>
        <div class="g3">
          <label class="f">Day<select class="in" value={day} onChange={(e) => setDay(Number(e.currentTarget.value))}>{DAYS.map((name, i) => <option key={name} value={i}>{name}</option>)}</select></label>
          <label class="f">Time zone<select class="in" value={zone} onChange={(e) => setZone(e.currentTarget.value)}>{zones.map((z) => <option key={z} value={z}>{z.replaceAll('_', ' ')}</option>)}</select></label>
        </div>
      </Form>
    </section>
  )
}
