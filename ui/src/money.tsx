// Money in the person's own currency, and what tokens and models cost.
import { put, type Price } from './api'
import { money, num } from './format'
import { loadMoney, useStore } from './store'

/** What to show money in. Without a rate for a currency, halOS's own, and without that dollars. */
export function useMoney() {
  const m = useStore().money
  const rates = m?.rates ?? { USD: 1 }
  const base = m && rates[m.default] ? m.default : 'USD'
  const code = m?.own && rates[m.own] ? m.own : base
  const usd = (n: number) => money(n * rates[code], code)
  return {
    code, usd,
    /** An amount in halOS's currency, such as the electricity. Without a rate it stays as it is. */
    local: (n: number) => (m && !rates[m.default] ? money(n, m.default) : usd(n / rates[base])),
    /** What a US dollar costs in halOS's currency, if halOS knows. */
    base: m ? rates[m.default] : 1,
    all: m,
  }
}

/** What an amount of tokens cost, after their number. Nothing for tokens of a model without a price. */
export function Cost({ micro }: { micro: number | undefined }) {
  const { usd } = useMoney()
  return micro ? <span class="cost"> ({usd(micro / 1e6)})</span> : null
}

export interface Quote extends Price { like: string; how: 'yours' | 'same' | 'name' | 'base' | 'size' }

/** A model's price, beside it in a list. */
export function ModelPrice({ price }: { price: Quote | null | undefined }) {
  const { usd } = useMoney()
  if (!price) return null
  const sure = price.how === 'yours' || price.how === 'same'
  return <span class="price" title={price.like ? 'The public price of ' + price.like : 'The price your admin set'}>{sure ? '' : 'About '}{usd(price.input)} in, {usd(price.output)} out per million tokens</span>
}

export function MoneyChoice() {
  const { all } = useMoney()
  if (!all) return null
  const codes = Object.keys(all.rates).sort()
  const base = all.rates[all.default] ? all.default : 'USD'
  return (
    <label class="r nw"><span>Show money in</span>
      <select class="in" style={{ width: 'auto' }} value={all.own && all.rates[all.own] ? all.own : ''} onChange={async (e) => { await put('/money', { currency: e.currentTarget.value || null }); await loadMoney() }}>
        <option value="">halOS’s currency ({base})</option>
        {codes.map((c) => <option key={c} value={c}>{c}</option>)}
      </select>
      {all.own && all.own !== 'USD' && all.rates[all.own] && <span class="mut sm">1 USD = {num(all.rates[all.own], 4)} {all.own}</span>}
    </label>
  )
}
