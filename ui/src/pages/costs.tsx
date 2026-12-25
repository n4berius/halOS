// What the machine's electricity costs, what each model costs, and whether the machine has paid for itself.
import { useRef, useState } from 'preact/hooks'
import { post, put, type CostModel, type CostSettings, type Costs, type Energy, type Price } from '../api'
import { Bars } from '../charts'
import { ago, date, duration, money, num, short } from '../format'
import { Cost, MoneyChoice, useMoney } from '../money'
import { loadMoney, say, useGet } from '../store'
import { Bar, Btn, Chip, Dialog, Form, Wait } from '../ui'

const CURRENCIES = ['USD', 'EUR', 'GBP', 'AUD', 'BRL', 'CAD', 'CHF', 'CNY', 'CZK', 'DKK', 'HKD', 'HUF', 'IDR', 'ILS', 'INR', 'JPY', 'KRW', 'MXN', 'MYR', 'NOK', 'NZD', 'PHP', 'PLN', 'RON', 'SEK', 'SGD', 'THB', 'TRY', 'TWD', 'UAH', 'VND', 'ZAR']
const SPANS = [['7d', '7 days'], ['30d', '30 days'], ['all', 'All time']] as const
type Span = (typeof SPANS)[number][0]

// halOS reads the chip's power, not the wall's. Strix Halo machines were measured at the wall at about
// 15 watts when idle and 140 to 170 under full load, where the chip itself takes some 5 and 120 to 140.
const LOSS = 1.1 // the power supply and the board
const REST = 10 // memory, drive and fans, in watts
const wall = (wh: number, seconds: number, s: CostSettings) => (wh * LOSS + (seconds / 3600) * (s.extra_watts || REST)) / 1000
const kwh = (e: Energy, s: CostSettings) => wall(e.busy_wh + e.idle_wh, e.busy_s + e.idle_s, s)
const watts = (wh: number, seconds: number, s: CostSettings) => (wall(wh, seconds, s) / (seconds / 3600)) * 1000
const units = (n: number) => num(n, n < 1 ? 3 : n < 100 ? 1 : 0) + ' kWh'
/** What tokens cost, in US dollars. */
const spent = (u: { input_cost?: number; output_cost?: number }) => ((u.input_cost ?? 0) + (u.output_cost ?? 0)) / 1e6

function Sum({ c }: { c: Costs }) {
  const { local } = useMoney()
  const s = c.settings, e = c.energy, used = kwh(e, s), time = e.busy_s + e.idle_s
  if (!c.sensor) return <p class="mut">This machine doesn’t tell how much power it uses.</p>
  return (
    <dl class="tally">
      <div><dt>Electricity</dt><dd class="big">{s.per_kwh === null ? units(used) : local(used * s.per_kwh)}</dd></div>
      {s.per_kwh !== null && <div><dt>Used</dt><dd>{units(used)}</dd></div>}
      {time > 0 && <div><dt>On average</dt><dd>{num(watts(e.busy_wh + e.idle_wh, time, s))} watts</dd></div>}
    </dl>
  )
}

/** For the dashboard. */
export function CostPanel() {
  const { data, error, reload } = useGet<Costs>('/costs?range=all', '', 30000)
  const [edit, setEdit] = useState(false)
  return (
    <section class="pn c">
      <div class="r"><h2>Electricity Costs</h2><span class="sp" /><a href="#/reporting/costs">See each day</a></div>
      {!data ? <Wait error={error} retry={reload} /> : <>
        <Sum c={data} />
        {data.sensor && <p class="mut">An estimate for the whole machine{data.power_since ? `, since ${date(data.power_since)}` : ''}.</p>}
        {data.settings.per_kwh === null && data.sensor && <button type="button" class="b" onClick={() => setEdit(true)}>Set your electricity price</button>}
        {edit && <Settings c={data} close={() => setEdit(false)} saved={reload} />}
      </>}
    </section>
  )
}

/** `auto`: the rate halOS read, which holds while the field is empty. */
function Rate({ currency, value, set, auto }: { currency: string; value: string; set: (v: string) => void; auto?: number }) {
  return <label class="f">What 1 US dollar costs, in {currency}{auto ? ' (optional)' : ''}<input class="in" type="number" inputMode="decimal" min={0} step="any" required={!auto} placeholder={auto ? String(auto) : ''} value={value} onInput={(e) => set(e.currentTarget.value)} />
    <span class="mut sm">Models have their prices in US dollars. {auto ? 'Empty, halOS takes the European Central Bank’s rate of the day.' : 'halOS has no rate for this currency, so write it here.'}</span></label>
}

function Settings({ c, close, saved }: { c: Costs; close: () => void; saved: () => void }) {
  const s = c.settings, e = c.energy
  const [currency, setCurrency] = useState(s.currency)
  const [price, setPrice] = useState(s.per_kwh === null ? '' : String(s.per_kwh))
  const [rate, setRate] = useState(s.per_dollar === 1 ? '' : String(s.per_dollar))
  const read = useMoney().all?.read ?? {}
  // What the chip's part of the idle power is at the wall.
  const chip = e.idle_s ? (e.idle_wh / (e.idle_s / 3600)) * LOSS : null
  const [idle, setIdle] = useState(s.extra_watts && chip !== null ? String(Math.round(chip + s.extra_watts)) : '')
  const per = Number(price)
  // 1: the rate halOS reads.
  const per_dollar = currency === 'USD' || !rate.trim() ? 1 : Number(rate)
  return (
    <Dialog title="Electricity price" close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => {
        await put('/costs', { ...s, currency, per_dollar, per_kwh: price.trim() ? per : null, extra_watts: chip === null ? s.extra_watts : idle ? Math.max(0.1, Number(idle) - chip) : 0 })
        saved(); await loadMoney(); close()
      }}>
        <label class="f">Currency of your electricity bill<select class="in" value={currency} onChange={(e) => { setCurrency(e.currentTarget.value); setRate('') }}>{CURRENCIES.map((c) => <option key={c} value={c}>{c}</option>)}</select></label>
        <label class="f">Electricity: price of 1 kWh, in {currency}<input class="in" type="number" inputMode="decimal" min={0} step="any" placeholder="0.14" value={price} onInput={(e) => setPrice(e.currentTarget.value)} />
          <span class="mut sm">It is on your electricity bill. 14 cents is 0.14.{per > 0 && ` 100 kWh then cost ${money(per * 100, currency)}.`}</span></label>
        {currency === 'USD' && per > 2 && <p class="note wa">That is a lot for 1 kWh. For {num(per)} cents, write {per / 100}.</p>}
        {currency === 'USD' && per > 0 && per < 0.01 && <p class="note wa">That is less than one cent for 1 kWh. For {num(per * 100, 2)} cents this is right. For 14 cents, write 0.14.</p>}
        {currency !== 'USD' && <Rate currency={currency} value={rate} set={setRate} auto={read[currency]} />}
        {chip !== null && <label class="f">Watts at the wall while idle (optional)<input class="in" type="number" inputMode="decimal" min={1} max={1000} step="any" placeholder={String(Math.round(chip + REST))} value={idle} onInput={(e) => setIdle(e.currentTarget.value)} />
          <span class="mut sm">Only if you have a power meter: what it shows while nothing runs. It makes the estimate better. Without it, halOS takes about {Math.round(chip + REST)} watts.</span></label>}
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
      <p class="mut">For a million tokens, in US dollars.</p>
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
/** What a million tokens of each model cost. */
function ModelPrices() {
  const { data: c, error, reload } = useGet<Costs>('/costs?range=all')
  const [model, setModel] = useState<CostModel | null>(null)
  const { usd, code } = useMoney()
  if (!c) return <Wait error={error} retry={reload} />
  return (
    <section class="pn c">
      <div class="r"><h2 class="fill">What each model costs</h2><Btn busy="Reading" run={async () => { await post('/costs/prices'); reload(); say('The prices are up to date') }}>Read the prices again</Btn></div>
      <p class="mut">Per million tokens, in {code}. halOS counts each request at its model’s price, also for limits in credits. Nobody pays it here.</p>
      {!c.models.length ? <p class="mut">No model has answered yet.</p> : <div class="tw"><table class="t cards">
        <thead><tr><th scope="col">Model</th><th scope="col">Input</th><th scope="col">Output</th><th scope="col">Used so far</th><th scope="col">Price of</th><th scope="col"><span class="vh">Action</span></th></tr></thead>
        <tbody>{c.models.filter((m) => m.name).map((m) => (
          <tr key={m.id}>
            <th scope="row">{m.name}</th>
            <td data-l="Input">{m.price ? usd(m.price.price.input) : <span class="mut">Not known</span>}</td><td data-l="Output">{m.price ? usd(m.price.price.output) : <span class="mut">Not known</span>}</td>
            <td data-l="Used so far">{short(m.input + m.output)}<Cost micro={m.input_cost + m.output_cost} /></td>
            <td data-l="Price of">{m.price ? <div class="c" style={{ gap: '4px' }}><span><Chip kind={HOW[m.price.how][1]}>{HOW[m.price.how][0]}</Chip></span>{m.price.like && <span class="mono">{m.price.like}</span>}</div> : <span class="mut">For credits, halOS takes a usual price</span>}</td>
            <td><button type="button" class="b" aria-label={'Price of ' + m.name} onClick={() => setModel(m)}>{m.price ? 'Change' : 'Set a price'}</button></td>
          </tr>
        ))}</tbody>
      </table></div>}
      <p class="mut sm lead">{c.list.at ? `Public prices of openrouter.ai, read ${ago(c.list.at).toLowerCase()}.` : 'halOS hasn’t read any prices yet.'} halOS reads them once a day and sends nothing about you or your models. A model that isn’t listed gets the price of the one it is named after or made from, or else of one of similar size. A new price counts from then on: what was used before keeps its cost.</p>
      {c.list.error && <p class="err">{c.list.error}</p>}
      {model && <OwnPrice m={model} s={c.settings} close={() => setModel(null)} saved={reload} />}
    </section>
  )
}

const LEAST = 7 // days of use, before a date says anything
/** What the machine cost, plus its electricity, less what its tokens would have cost online. */
function Payback({ c, saved }: { c: Costs; saved: () => void }) {
  const s = c.settings
  const { local, base } = useMoney()
  const [edit, setEdit] = useState(false)
  const off = s.paid === null
  const dialog = edit && <PaidDialog s={s} close={() => setEdit(false)} saved={saved} />
  if (off) return (
    <section class="pn c">
      <h2>Has it paid for itself?</h2>
      <p class="mut">Write what you paid for the machine. halOS then sets the electricity and what its tokens cost at the models’ prices against that.</p>
      <div class="r"><button type="button" class="b" onClick={() => setEdit(true)}>Turn on</button></div>
      {dialog}
    </section>
  )
  if (!base) return (
    <section class="pn c">
      <h2>Has it paid for itself?</h2>
      <p class="mut">halOS has no rate for {s.currency}. Write what 1 US dollar costs under “Change the price”.</p>
    </section>
  )
  const paid = s.paid!, power = kwh(c.energy, s) * (s.per_kwh ?? 0)
  // Everything here is in halOS’s currency.
  const value = c.models.reduce((n, m) => n + spent(m), 0) * base
  const net = value - power
  // The pace of the last 30 days, or of those since halOS measures the power.
  const since = c.power_since === null ? 0 : Math.max(1, Math.min(30, (Date.now() / 1000 - c.power_since) / DAY))
  const pace = !since ? 0 : c.days.slice(-Math.ceil(since)).reduce((n, d) => {
    const made = Object.values(d.models).reduce((all, u) => all + spent(u), 0) * base
    return n + made - kwh(d.energy, s) * (s.per_kwh ?? 0)
  }, 0) / since
  const left = (paid - net) / pace
  const says = net >= paid ? 'It has paid for itself.'
    : since < LEAST ? `halOS can say when it pays for itself after ${LEAST} days of use.`
    : pace <= 0 ? 'It isn’t paying for itself at the pace of the last 30 days: the electricity costs more than the tokens are worth.'
    : left > 20 * 365 ? 'At the pace of the last 30 days, that takes more than 20 years.'
    : `At the pace of the last 30 days, it pays for itself around ${new Date(Date.now() + left * DAY * 1000).toLocaleDateString('en-US', { month: 'long', year: 'numeric' })}.`
  return (
    <section class="pn c">
      <div class="r"><h2 class="fill">Has it paid for itself?</h2><button type="button" class="b" onClick={() => setEdit(true)}>Change</button><Btn run={async () => { await put('/costs', { ...s, paid: null }); saved() }}>Turn off</Btn></div>
      <Bar part={Math.max(0, Math.min(1, net / paid))} label="Paid for so far" />
      <p><b>{num(Math.max(0, (net / paid) * 100), 1)}%.</b> {says}</p>
      <dl class="tally">
        <div><dt>Still to go</dt><dd class="big">{local(Math.max(0, paid - net))}</dd></div>
        <div><dt>What you paid, plus electricity</dt><dd>{local(paid + power)}</dd></div>
        <div><dt>Cost of the tokens</dt><dd>{local(value)}</dd></div>
      </dl>
      <p class="mut sm lead">The cost of the tokens is what they come to at the models’ prices above. It is an estimate.{s.per_kwh === null && ' Set your electricity price too, or the electricity counts as free.'}</p>
      {dialog}
    </section>
  )
}

function PaidDialog({ s, close, saved }: { s: CostSettings; close: () => void; saved: () => void }) {
  const [paid, setPaid] = useState(s.paid === null ? '' : String(s.paid))
  return (
    <Dialog title="What the machine cost" close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => { await put('/costs', { ...s, paid: Number(paid) }); saved(); close() }}>
        <label class="f">What you paid, in {s.currency}<input class="in" type="number" inputMode="decimal" required min={1} max={1e9} step="any" placeholder="2000" value={paid} onInput={(e) => setPaid(e.currentTarget.value)} /></label>
      </Form>
    </Dialog>
  )
}

const DAY = 86400
export function CostPage() {
  const [span, setSpan] = useState<Span>('all')
  const [edit, setEdit] = useState(false)
  const { local: cash } = useMoney()
  const { data, error, reload } = useGet<Costs>('/costs?range=' + span, '', 30000)
  const ever = useGet<Costs>('/costs?range=all', '', 30000)
  // The numbers stay while those of another range are on their way.
  const last = useRef<Costs | null>(null)
  if (data) last.current = data
  const c = data ?? last.current
  if (!c) return <Wait error={error} retry={reload} />
  const again = () => { reload(); ever.reload() }
  const s = c.settings, e = c.energy, per = s.per_kwh
  // A day is one of UTC, and stands at the same date here.
  const local = (day: number) => { const d = new Date(day * DAY * 1000); return Math.floor(new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()).getTime() / 1000) }
  // Not the empty days before halOS measured the power, but at least a week.
  const first = c.days.findIndex((d) => d.energy.busy_s + d.energy.idle_s > 0)
  const days = c.days.slice(Math.max(0, Math.min(first < 0 ? c.days.length : first, c.days.length - 7)))
  const from = local(days[0].day)
  const part = (wh: number, sec: number) => sec ? <>{per === null ? units(wall(wh, sec, s)) : cash(wall(wh, sec, s) * per)}<span class="mut sm"> in {duration(sec)}, at {num(watts(wh, sec, s))} watts</span></> : 'None in this time'
  return (
    <>
      <div class="r" role="group" aria-label="Time range">
        {SPANS.map(([id, name]) => <button key={id} type="button" class={'b' + (span === id ? ' p' : '')} aria-pressed={span === id} onClick={() => setSpan(id)}>{name}</button>)}
        <span class="sp" />
        <button type="button" class={per === null ? 'b p' : 'b'} onClick={() => setEdit(true)}>{per === null ? 'Set your electricity price' : 'Change the price'}</button>
      </div>
      <MoneyChoice />
      {error && <p class="err" role="alert">{error}</p>}
      <section class="pn c">
        <h2>{span === 'all' ? 'All time' : 'The last ' + SPANS.find(([id]) => id === span)![1]}</h2>
        <Sum c={c} />
        {c.sensor && <>
          <p class="mut lead">An estimate for the whole machine{per !== null && `, at ${cash(per)} for 1 kWh`}{span === 'all' && c.power_since ? `, since ${date(c.power_since)}` : ''}.</p>
          <details><summary>How it is worked out</summary><div class="c">
            <p>While writing answers: {part(e.busy_wh, e.busy_s)}</p>
            <p>The rest of the time: {part(e.idle_wh, e.idle_s)}</p>
            <p class="mut sm lead">halOS measures the chip, with its processor, GPU and NPU, every two seconds. To get to the power at the wall, it adds a tenth for the power supply, and {num(s.extra_watts || REST)} watts for memory, drive and fans{s.extra_watts ? ', from the number you measured' : ', which is about what others measured on machines like this. If you have a power meter, you can correct that under ' + (per === null ? 'Set your electricity price' : 'Change the price')}.</p>
          </div></details>
        </>}
      </section>
      {c.sensor && <Bars title="Each day" series={[{ name: 'Electricity' }]} slots={days.map((d, i) => ({ t: from + i * DAY, v: [kwh(d.energy, s) * (per ?? 1)] }))}
        from={from} end={from + days.length * DAY} step={DAY} show={(n) => (per === null ? units(n) : cash(n))} note="Electricity" />}
      <ModelPrices />
      {c.sensor && ever.data && <Payback c={ever.data} saved={again} />}
      {edit && <Settings c={ever.data ?? c} close={() => setEdit(false)} saved={again} />}
    </>
  )
}
