// My access: all that a person without admin rights sees besides the chat.
import { useState } from 'preact/hooks'
import type { Key, UsedLimit } from '../api'
import { plain, tokens } from '../format'
import { Cost, MoneyChoice } from '../money'
import { theEngine, useGet, useStore } from '../store'
import { CopyLine, EngineChip, Wait } from '../ui'
import { Account } from './account'
import { KeyTable, NewKey } from './keys'
import { LimitUse, Near } from './limits'
import { SignInPanel } from './signin'

export function MyAccess() {
  const { overview } = useStore()
  const usage = useGet<{ tokens_month: number; requests_month: number; cost_month: number; limit: UsedLimit | null }>('/usage/me', '', 30000)
  const keys = useGet<Key[]>('/keys')
  const [adding, setAdding] = useState(false)
  const e = theEngine(overview)
  return (
    <>
      <Near limit={usage.data?.limit} asked={usage.reload} />
      {keys.data?.filter((k) => k.limit_by_admin).map((k) => <Near key={k.id} limit={k.limit} id={k.id} name={k.name} asked={keys.reload} />)}
      <div class="g2 even">
        <section class="pn c">
          <h2>Connect your app</h2>
          <p class="mut">Works with any app that speaks the OpenAI or Anthropic API. Give the app this address and one of your keys.</p>
          <CopyLine text={location.origin + '/v1'} />
          {e?.model && <div><div class="r"><b>{e.model.name}</b><EngineChip e={e} /></div><p class="mut sm">Model name for apps: <span class="mono">{e.model_name}</span></p></div>}
          <a class="b p" href="#/connect">Set up an app</a>
        </section>
        <section class="pn c">
          <h2>Your use this month</h2>
          {usage.data ? <><div class="big">{tokens(usage.data.tokens_month)} tokens<Cost micro={usage.data.cost_month} /></div><p class="mut">From {plain(usage.data.requests_month, 'request')}. A token is about three quarters of a word.</p>{usage.data.limit && <LimitUse limit={usage.data.limit} />}{usage.data.cost_month > 0 && <p class="mut sm">The amount in parentheses is what the tokens cost at the models’ prices. Nobody pays it here.</p>}<MoneyChoice /></> : <p class={usage.error ? 'err' : 'mut'}>{usage.error || 'Loading'}</p>}
        </section>
      </div>
      {keys.data ? (
        <section class="pn c">
          <div class="r"><h2>Your keys</h2><span class="sp" /><button type="button" class="b p" onClick={() => setAdding(true)}>Create an API key</button></div>
          <KeyTable keys={keys.data} kind="user" changed={keys.reload} />
        </section>
      ) : <Wait error={keys.error} retry={keys.reload} />}
      <SignInPanel />
      <div class="g2"><section class="pn c"><h2>Change your password</h2><Account /></section></div>
      {adding && <NewKey kind="user" close={() => setAdding(false)} made={keys.reload} />}
    </>
  )
}
