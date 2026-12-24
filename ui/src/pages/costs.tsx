// What the work done here cost in electricity, next to what the same tokens would have cost from an online service.
import { useRef, useState } from 'preact/hooks'
import { post, put, type CostModel, type CostSettings, type Costs, type Energy, type Price } from '../api'
import { Bars } from '../charts'
import { ago, date, duration, money, num, tokens } from '../format'
import { say, useGet } from '../store'
import { Btn, Chip, Dialog, Form, Wait } from '../ui'

const CURRENCIES = ['USD', 'EUR', 'GBP', 'AUD', 'BRL', 'CAD', 'CHF', 'CNY', 'CZK', 'DKK', 'HKD', 'HUF', 'IDR', 'ILS', 'INR', 'JPY', 'KRW', 'MXN', 'MYR', 'NOK', 'NZD', 'PHP', 'PLN', 'RON', 'SEK', 'SGD', 'THB', 'TRY', 'TWD', 'UAH', 'VND', 'ZAR']
const SPANS = [['7d', '7 days'], ['30d', '30 days'], ['all', 'All time']] as const
type Span = (typeof SPANS)[number][0]
type Use = { input: number; output: number; cached: number }

/** In the person's own currency. What the service would still have known costs less there, if it says so. */
const elsewhere = (u: Use, p: Price, s: CostSettings) => (((u.input - u.cached) * p.input + u.cached * (p.cached ?? p.input) + u.output * p.output) / 1e6) * s.per_dollar
const kwh = (e: Energy, s: CostSettings) => (e.busy_wh + e.idle_wh + ((e.busy_s + e.idle_s) / 3600) * s.extra_watts) / 1000
const units = (n: number) => num(n, n < 1 ? 3 : n < 100 ? 1 : 0) + ' kWh'
const total = (c: Costs) => c.models.reduce((n, m) => n + (m.price ? elsewhere(m, m.price.price, c.settings) : 0), 0)

/** Electricity here, the same tokens elsewhere, and what is between them. */
function Sides({ c }: { c: Costs }) {
  const s = c.settings, there = total(c), power = kwh(c.energy, s)
  const here = s.per_kwh !== null && c.sensor ? power * s.per_kwh : null
  const less = here !== null ? there - here : null
  return (
    <dl class="tally">
      <div><dt>The same tokens elsewhere</dt><dd class="big">{money(there, s.currency)}</dd></div>
      <div><dt>Electricity here</dt><dd>{!c.sensor ? 'Not measured' : here === null ? units(power) : money(here, s.currency)}</dd></div>
      {less !== null && <div><dt>{less >= 0 ? 'Saved' : 'Cost more here'}</dt><dd>{money(Math.abs(less), s.currency)}</dd></div>}
    </dl>
  )
}

/** For the dashboard. */
export function CostPanel() {
  const { data, error, reload } = useGet<Costs>('/costs?range=all', '', 30000)
  const [edit, setEdit] = useState(false)
  return (
    <section class="pn c">
      <div class="r"><h2>What it costs</h2><span class="sp" /><a href="#/reporting/costs">See how it is worked out</a></div>
      {!data ? <Wait error={error} retry={reload} /> : <>
        <Sides c={data} />
        <p class="mut">An estimate.{data.power_since ? ` Electricity counts since ${date(data.power_since)}, at the chip.` : ''}</p>
        {data.settings.per_kwh === null && data.sensor && <button type="button" class="b" onClick={() => setEdit(true)}>Set your electricity price</button>}
        {edit && <Settings s={data.settings} close={() => setEdit(false)} saved={reload} />}
      </>}
    </section>
  )
}

function Settings({ s, close, saved }: { s: CostSettings; close: () => void; saved: () => void }) {
  const [currency, setCurrency] = useState(s.currency)
  const [price, setPrice] = useState(s.per_kwh === null ? '' : String(s.per_kwh))
  const [rate, setRate] = useState(s.currency === 'USD' ? '' : String(s.per_dollar))
  const [extra, setExtra] = useState(String(s.extra_watts))
  const per = Number(price), dollar = currency === 'USD' ? 1 : Number(rate)
  return (
    <Dialog title="Prices" close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => {
        await put('/costs', { ...s, currency, per_dollar: dollar, per_kwh: price.trim() ? per : null, extra_watts: Number(extra) || 0 })
        saved(); close()
      }}>
        <label class="f">Currency<select class="in" value={currency} onChange={(e) => { setCurrency(e.currentTarget.value); setRate('') }}>{CURRENCIES.map((c) => <option key={c} value={c}>{c}</option>)}</select></label>
        <label class="f">Electricity: price of 1 kWh, in {currency}<input class="in" type="number" inputMode="decimal" min={0} step="any" placeholder="0.14" value={price} onInput={(e) => setPrice(e.currentTarget.value)} />
          <span class="mut sm">It is on your electricity bill. 14 cents is 0.14.{per > 0 && ` 100 kWh then cost ${money(per * 100, currency)}.`}</span></label>
        {dollar > 0 && per / dollar > 2 && <p class="note wa">That is a lot for 1 kWh. For {num(per)} cents, write {per / 100}.</p>}
        {dollar > 0 && per > 0 && per / dollar < 0.01 && <p class="note wa">That is less than one cent for 1 kWh. For {num(per * 100, 2)} cents this is right. For 14 cents, write 0.14.</p>}
        {currency !== 'USD' && <label class="f">What 1 US dollar costs, in {currency}<input class="in" type="number" inputMode="decimal" min={0} step="any" required value={rate} onInput={(e) => setRate(e.currentTarget.value)} /><span class="mut sm">Online services have their prices in US dollars.</span></label>}
        <label class="f">Rest of the machine, in watts<input class="in" type="number" inputMode="decimal" min={0} max={2000} step="any" value={extra} onInput={(e) => setExtra(e.currentTarget.value)} />
          <span class="mut sm">halOS measures the chip, with its processor, GPU and NPU. Memory, drive, fans and power supply come on top. If you have a power meter, write how much more it shows. Otherwise leave 0.</span></label>
      </Form>
    </Dialog>
  )
}

function OwnPrice({ m, s, close, saved }: { m: CostModel; s: CostSettings; close: () => void; saved: () => void }) {
  const [input, setInput] = useState(m.price ? String(m.price.price.input) : '')
  const [output, setOutput] = useState(m.price ? String(m.price.price.output) : '')
  const save = async (p: Price | null) => {
    const { [m.id]: _, ...rest } = s.prices
    await put('/costs', { ...s, prices: p ? { ...rest, [m.id]: p } : rest })
    saved(); close()
  }
  return (
    <Dialog title={'Price of ' + m.name} close={close}>
      <p class="mut">What an online service asks for a million tokens, in US dollars.</p>
      <Form ok="Save" busy="Saving" onCancel={close} run={() => save({ input: Number(input), output: Number(output) })}>
        <label class="f">Input<input class="in" type="number" inputMode="decimal" required min={0} step="any" value={input} onInput={(e) => setInput(e.currentTarget.value)} /></label>
        <label class="f">Output<input class="in" type="number" inputMode="decimal" required min={0} step="any" value={output} onInput={(e) => setOutput(e.currentTarget.value)} /></label>
      </Form>
      {m.price?.how === 'yours' && <Btn run={() => save(null)}>Use the public price again</Btn>}
    </Dialog>
  )
}

const HOW: Record<NonNullable<CostModel['price']>['how'], [string, 'ok' | 'wa' | 'in2' | '']> = {
  yours: ['Your price', 'in2'], same: ['Same model', 'ok'], name: ['Close match by name', ''], base: ['What it was made from', ''], size: ['A model of similar size', 'wa'],
}
const dollars = (n: number) => money(n, 'USD')

export function CostPage() {
  const [span, setSpan] = useState<Span>('all')
  const [edit, setEdit] = useState(false)
  const [model, setModel] = useState<CostModel | null>(null)
  const { data, error, reload } = useGet<Costs>('/costs?range=' + span, '', 30000)
  // The numbers stay while those of another range are on their way.
  const last = useRef<Costs | null>(null)
  if (data) last.current = data
  const c = data ?? last.current
  if (!c) return <Wait error={error} retry={reload} />
  const s = c.settings, e = c.energy, currency = s.currency
  const unknown = c.models.filter((m) => !m.price)
  const at = (wh: number, sec: number) => (wh + (sec / 3600) * s.extra_watts) / 1000
  const cost = (n: number) => units(n) + (s.per_kwh !== null ? ', ' + money(n * s.per_kwh, currency) : '')
  // A day is one of UTC, and stands at the same date here.
  const local = (day: number) => { const d = new Date(day * 86400000); return Math.floor(new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()).getTime() / 1000) }
  const from = local(c.days[0].day)
  const price = new Map(c.models.map((m) => [m.id, m.price?.price]))
  const both = c.sensor && s.per_kwh !== null
  const slots = c.days.map((d, i) => {
    const there = Object.entries(d.models).reduce((n, [id, u]) => { const p = price.get(id); return n + (p ? elsewhere(u, p, s) : 0) }, 0)
    return { t: from + i * 86400, v: both ? [there, kwh(d.energy, s) * s.per_kwh!] : [there] }
  })
  return (
    <>
      <div class="r" role="group" aria-label="Time range">
        {SPANS.map(([id, name]) => <button key={id} type="button" class={'b' + (span === id ? ' p' : '')} aria-pressed={span === id} onClick={() => setSpan(id)}>{name}</button>)}
        <span class="sp" />
        <button type="button" class={s.per_kwh === null ? 'b p' : 'b'} onClick={() => setEdit(true)}>{s.per_kwh === null ? 'Set your electricity price' : 'Change prices'}</button>
      </div>
      {error && <p class="err" role="alert">{error}</p>}
      <section class="pn c">
        <h2>{span === 'all' ? 'All time' : 'The last ' + SPANS.find(([id]) => id === span)![1]}</h2>
        <Sides c={c} />
        <p class="mut lead">This is an estimate. It compares the electricity with the price of the same tokens from an online service, and leaves out what the machine itself cost.{span === 'all' && c.power_since && c.power_since - c.since > 86400 ? ` Tokens count since ${date(c.since)}, electricity since ${date(c.power_since)}.` : ''}</p>
      </section>
      <Bars title="Each day" series={both ? [{ name: 'The same tokens elsewhere' }, { name: 'Electricity here', color: 'var(--s2)' }] : [{ name: 'The same tokens elsewhere' }]}
        slots={slots} from={from} end={from + c.days.length * 86400} step={86400} show={(n) => money(n, currency)} note="The same tokens elsewhere" />
      <section class="pn c">
        <h2>Electricity</h2>
        {!c.sensor ? <p class="mut">This machine doesn’t tell how much power it uses.</p> : <>
          <dl class="tally">
            <div><dt>All together</dt><dd class="big">{units(kwh(e, s))}</dd></div>
            <div><dt>While writing answers</dt><dd>{cost(at(e.busy_wh, e.busy_s))}</dd><p class="mut sm">{e.busy_s ? `In ${duration(e.busy_s)}, at ${num((e.busy_wh / e.busy_s) * 3600 + s.extra_watts)} watts` : 'None in this time'}</p></div>
            <div><dt>The rest of the time</dt><dd>{cost(at(e.idle_wh, e.idle_s))}</dd><p class="mut sm">{e.idle_s ? `In ${duration(e.idle_s)}, at ${num((e.idle_wh / e.idle_s) * 3600 + s.extra_watts)} watts` : 'None in this time'}</p></div>
          </dl>
          <p class="mut sm lead">Measured every five seconds at the chip, with its processor, GPU and NPU{s.extra_watts ? `, plus the ${num(s.extra_watts)} watts you set for the rest of the machine` : '. The power at the wall is higher, and you can add the difference under Change prices'}.</p>
        </>}
      </section>
      <section class="pn c">
        <div class="r"><h2 class="fill">The same tokens elsewhere</h2><Btn busy="Reading" run={async () => { await post('/costs/prices'); reload(); say('The prices are up to date') }}>Read the prices again</Btn></div>
        {!c.models.length ? <p class="mut">No tokens in this time.</p> : <div class="tw"><table class="t cards">
          <thead><tr><th scope="col">Model</th><th scope="col">Input</th><th scope="col">Output</th><th scope="col">Price for a million</th><th scope="col">Would have cost</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
          <tbody>{c.models.map((m) => (
            <tr key={m.id}>
              <th scope="row">{m.name || 'Before 0.0.7'}{!m.name && <div class="mut sm" style={{ fontWeight: 400 }}>halOS didn’t note the model then, so this is the price of the one you use now.</div>}</th>
              <td data-l="Input">{tokens(m.input)}{m.cached > 0 && <div class="mut sm">{tokens(m.cached)} still known</div>}</td><td data-l="Output">{tokens(m.output)}</td>
              <td data-l="Price for a million">{!m.price ? <span class="mut">No price found</span> : <div class="c" style={{ gap: '4px' }}><span>{dollars(m.price.price.input)} in, {dollars(m.price.price.output)} out</span><span><Chip kind={HOW[m.price.how][1]}>{HOW[m.price.how][0]}</Chip></span>{m.price.like && <span class="mono">{m.price.like}</span>}</div>}</td>
              <td data-l="Would have cost"><b>{m.price ? money(elsewhere(m, m.price.price, s), currency) : 'Not counted'}</b></td>
              <td>{m.name && <button type="button" class="b" aria-label={'Price of ' + m.name} onClick={() => setModel(m)}>{m.price ? 'Change' : 'Set a price'}</button>}</td>
            </tr>
          ))}</tbody>
        </table></div>}
        {unknown.length > 0 && c.list.models > 0 && <p class="mut sm">Models without a price aren’t in the sum.</p>}
        <p class="mut sm lead">{c.list.at ? `Public prices of openrouter.ai, in US dollars, read ${ago(c.list.at).toLowerCase()}.` : 'halOS hasn’t read any prices yet.'} halOS reads them once a day and sends nothing about you or your models. A model that isn’t listed gets the price of the one it is named after or made from, or else of one of similar size. Input that the service would still have known counts at its lower price, if it has one.</p>
        {c.list.error && <p class="err">{c.list.error}</p>}
      </section>
      {edit && <Settings s={s} close={() => setEdit(false)} saved={reload} />}
      {model && <OwnPrice m={model} s={s} close={() => setModel(null)} saved={reload} />}
    </>
  )
}
