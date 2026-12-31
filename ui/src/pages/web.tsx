// Web search and page reading for apps: the admin's settings, and the steps to connect an app.
// There is no search page for people.
import { useState } from 'preact/hooks'
import { post, put, type WebSearch, type WebSource } from '../api'
import { Installing, install, uninstall } from '../engine'
import { isAdmin, say, useGet } from '../store'
import { CodeBox, Btn, CopyLine, Form, Tabs, Toggle, Wait } from '../ui'
import { NewKey } from './keys'
import { APPS, FILES } from './memories'

const SOURCES: [WebSource, string, string, string][] = [
  ['searxng', 'SearXNG', 'Free, no account. Runs on this machine.', 'Search sites often refuse it, so some searches find nothing. The search sites see your internet address.'],
  ['brave', 'Brave', 'Your own key. $5 free a month, then paid.', 'Brave sees what your apps search for, under your account.'],
  ['tavily', 'Tavily', 'Your own key. 1,000 free searches a month.', 'Tavily sees what your apps search for, and may use it to improve its service.'],
]

export function WebPanel() {
  const { data, error, reload } = useGet<WebSearch>('/websearch', '', 3000)
  if (!data?.used) return <Wait error={error} retry={reload} />
  return <Panel data={data} reload={reload} />
}

function Panel({ data, reload }: { data: WebSearch; reload: () => void }) {
  // What is chosen on the page and not saved yet.
  const [source, setSource] = useState(data.source)
  const [key, setKey] = useState('')
  const [day, setDay] = useState(String(data.searches_day))
  const [pages, setPages] = useState(String(data.pages_day))
  const [month, setMonth] = useState(String(data.searches_month))
  const [tried, setTried] = useState('')
  const [, id, , sees] = SOURCES.find((x) => x[0] === source)!.map(String) as [string, string, string, string]
  const save = async (on = data.on) => {
    await put('/websearch', { on, source, key, searches_day: Number(day), pages_day: Number(pages), searches_month: Number(month) })
    setKey('')
    setTried('')
    reload()
    say('Saved')
  }
  const saved = source === 'brave' ? data.has_brave : source === 'tavily' ? data.has_tavily : false
  const x = data.searxng
  const tryIt = async () => {
    setTried('')
    const r = await post<{ found: number; no_answer_from: string[] | null }>('/websearch/try', {})
    const refused = r.no_answer_from?.length ? ' No answer from ' + r.no_answer_from.join(', ') + '.' : ''
    setTried((r.found ? 'It works: ' + r.found + (r.found === 1 ? ' result.' : ' results.') : 'Nothing was found.') + refused)
    reload()
  }
  return (
    <>
      <section class="pn c">
        <div><h2>Web search</h2><p class="mut" style={{ marginTop: '4px' }}>Lets your apps and agents search the web and read pages. There is no search page for people.</p></div>
        <div class="set"><div>Web access for apps<div class="mut sm">Only for keys you allow it for.</div></div><Toggle on={data.on} label="Web access for apps" set={(on) => { save(on).catch(() => say('halOS didn’t save that. Try again.', true)) }} /></div>
        {data.on && <p class="mut sm">Next: <a href="#/connect/web">connect an app</a>.</p>}
      </section>
      <section class="pn c">
        <h2>Search with</h2>
        <div class="g3 four" role="group" aria-label="Search with">
          {SOURCES.map(([s, name, what]) => <button key={s} type="button" class="pick" aria-pressed={source === s} onClick={() => { setSource(s); setKey(''); setTried('') }}><h2>{name}</h2><span class="mut sm">{what}</span></button>)}
        </div>
        <p class="note">{sees}</p>
        {source !== 'searxng' && x.installed && <div class="r"><span class="mut sm grow">SearXNG is still installed.</span><Btn kind="d" busy="Checking" label="Uninstall SearXNG" run={() => uninstall('searxng', 'SearXNG', reload)}>Uninstall SearXNG</Btn></div>}
        {source === 'searxng' && <>
          <Installing id="searxng" name="SearXNG" installing={x.installing} error={x.install_error} />
          {!x.installed && !x.installing && <div class="r"><Btn kind="p" run={() => install('searxng').then(reload)}>Install SearXNG</Btn><span class="mut sm">About 100 MB to download.</span></div>}
          {x.installed && x.start_error && <p class="note wa">{x.start_error}</p>}
          {x.installed && <div class="r"><span class="mut sm grow">{x.start_error ? 'Installed.' : x.running ? 'Installed and running.' : data.on && data.source === 'searxng' ? 'Installed. Starting.' : 'Installed. It runs while web access is on and SearXNG is chosen.'}</span><Btn kind="d" busy="Checking" run={() => uninstall('searxng', 'SearXNG', reload)}>Uninstall</Btn></div>}
        </>}
        <Form ok="Save" busy="Saving" run={() => save()}>
          {source !== 'searxng' && <label class="f">{id} key<input class="in" type="password" autocomplete="off" value={key} placeholder={saved ? 'Saved' : ''} onInput={(e) => setKey(e.currentTarget.value)} /><span class="mut sm">{saved ? 'Type a new one to change it.' : 'Kept encrypted on this machine.'}</span></label>}
        </Form>
        {data.source === source && <div class="r"><Btn busy="Searching" run={tryIt}>Try a search</Btn>{tried && <span class="sm" role="status">{tried}</span>}</div>}
      </section>
      <section class="pn c">
        <h2>Limits</h2>
        <Form ok="Save limits" busy="Saving" run={() => save()}>
          <div class="g2">
            <label class="f">Searches a day, each key<input class="in" type="number" min={0} max={1000000} required value={day} onInput={(e) => setDay(e.currentTarget.value)} /></label>
            <label class="f">Pages read a day, each key<input class="in" type="number" min={0} max={1000000} required value={pages} onInput={(e) => setPages(e.currentTarget.value)} /></label>
          </div>
          <label class="f">Searches a month, all keys together<input class="in" type="number" min={0} max={1000000} required value={month} onInput={(e) => setMonth(e.currentTarget.value)} /><span class="mut sm">Stops here, so a paid service can’t run up a bill. 1,000 fits inside the free amounts. {data.searched_month} used this month.</span></label>
        </Form>
        <p style={{ margin: 0 }}><b>Used today</b></p>
        {data.used.length ? <div class="tw"><table class="t cards">
          <thead><tr><th scope="col">Key</th><th scope="col">Searches</th><th scope="col">Pages</th></tr></thead>
          <tbody>{data.used.map((u) => <tr key={u.id}><th scope="row">{u.name}</th><td data-l="Searches">{u.searches}</td><td data-l="Pages">{u.pages}</td></tr>)}</tbody>
        </table></div> : <p class="mut">No key may use the web yet. Make one under <a href="#/connect/web">Connect an app</a>.</p>}
        <p class="mut sm">Apps can’t use this to reach your home network or this machine. halOS counts searches and pages, and doesn’t keep what was searched.</p>
      </section>
    </>
  )
}

export function ConnectWeb({ app }: { app: string }) {
  const at = location.origin
  const admin = isAdmin()
  const { data, error, reload } = useGet<WebSearch>('/websearch', '', 10000)
  const [making, setMaking] = useState(false)
  const [made, setMade] = useState('')
  const [id, name, code, where] = APPS.find((a) => a[0] === app) ?? APPS[0]
  // The same address as for memories. A name of its own, so that both can be there.
  const text = code(at, made || 'YOUR_KEY').replaceAll('halos-memory', 'halos-web')
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <>
      <p class="mut lead">Let your apps and agents search the web and read pages, also with a model on this machine.</p>
      {!data.on && <p class="note wa">Web search is off. {admin ? <a href="#/settings/web">Turn it on in Settings</a> : 'Ask an admin to turn it on.'}</p>}
      <section class="pn c">
        <h2>1. Get a key with web access</h2>
        {admin ? <>
          <p class="mut">In the new key, set Web to “Search and read”.</p>
          <div class="r"><button type="button" class="b p" onClick={() => setMaking(true)}>Make a key</button><a class="b" href="#/settings/web">Web search settings</a></div>
          {made && <p class="note sm">Made now, and filled in below. halOS shows it only until you leave this page.</p>}
        </> : <p class="mut">An admin has to make it for you, under Users and keys.</p>}
      </section>
      <Tabs base="/connect/web" now={id} label="Apps" items={APPS.map((a) => [a[0], a[1]] as [string, string])} />
      <section class="pn c guide">
        <h2>2. Add it to {name}</h2>
        <p class="mut">{where}</p>
        <CodeBox name={FILES[id] ?? 'Add this'} text={text} />
      </section>
      <section class="pn c"><h2>Without MCP</h2><p class="mut">Any program can search and read over plain web addresses with the same key.</p><CopyLine text={at + '/v1/web/search'} /><CopyLine text={at + '/v1/web/read'} /></section>
      {making && <NewKey kind="user" web close={() => setMaking(false)} made={() => {}} got={setMade} />}
    </>
  )
}
