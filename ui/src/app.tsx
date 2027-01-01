// Decides what to show: loading, first run, sign-in, or the pages with their frame.
import type { ComponentType } from 'preact'
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks'
import { get, post, type Live, type Session, type System } from './api'
import { bytes } from './format'
import { own } from './path'
import { activeJobs, explain, go, isAdmin, refresh, say, set, setSession, signOut, useGet, useRoute, useStore } from './store'
import { Falling, Greeting, Halo, season, useSeasonal } from './seasonal'
import type { Today } from './season'
import { AskHost, Bar, Btn, Chip, Dialog, Toasts, Toggle, part } from './ui'
import { Account } from './pages/account'
import { Chat, newChat } from './pages/chat'
import { Connect } from './pages/connect'
import { Memories } from './pages/memories'
import { Credentials } from './pages/credentials'
import { Dashboard } from './pages/dashboard'
import { Engines } from './pages/engines'
import { Gate } from './pages/gate'
import { InvitePage } from './pages/invites'
import { Halogen } from './pages/halogen'
import { Help } from './pages/help'
import { InstallPage, LivePanel } from './pages/live'
import { MachinesPage, NexusNote, WorkerNote } from './pages/machines'
import { ModelsPage } from './pages/models'
import { keep } from './pages/network'
import { MyAccess } from './pages/access'
import { Bench } from './pages/bench'
import { Reporting } from './pages/reporting'
import { Storage } from './pages/storage'
import { Talk } from './pages/talk'
import { helpFor } from './guide'
import { Tour, isMain, startTour } from './tour'
import { ChatSide, I, ICON, MachineCard, Doing, Palette, Settings, sectionOf, type Place } from './shell'
import { LogsPanel } from './pages/logs'
import { SelfTestPanel } from './pages/selftest'
import { Artifacts } from './pages/artifacts'
import { ComfyUI } from './pages/comfyui'
import { AgentWorld } from './pages/agentworld'
import { Pictures } from './pages/pictures'
import { Sounds } from './pages/sounds'
import { Speech } from './pages/speech'

interface Page { id: string; name: string; icon: string; page: ComponentType<{ sub: string[] }> }
const CHAT: Page = { id: 'chat', name: 'Chat', icon: 'M4 5h16v11h-9l-5 4v-4H4zM8 9h8M8 12h5', page: Talk }
const CONNECT: Page = { id: 'connect', name: 'Connect an app', icon: 'M9 7V3M15 7V3M6 7h12v4a6 6 0 01-12 0zM12 17v4', page: Connect }
const HELP: Page = { id: 'help', name: 'Help', icon: 'M12 21a9 9 0 100-18 9 9 0 000 18zM9.5 9.5a2.5 2.5 0 114 2c-1 .7-1.5 1.2-1.5 2.5M12 17.5v.01', page: Help }
const ADMIN: Page[] = [
  { id: 'dashboard', name: 'Dashboard', icon: 'M4 13h6V4H4zM14 20h6v-9h-6zM4 20h6v-3H4zM14 4v3h6V4z', page: Dashboard },
  CHAT,
  { id: 'engines', name: 'Engines', icon: 'M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4', page: Engines },
  { id: 'models', name: 'Models', icon: 'M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9', page: ModelsPage },
  { id: 'benchmarks', name: 'Benchmarks', icon: 'M4 18a8 8 0 1116 0M12 18l4-6', page: Bench },
  { id: 'storage', name: 'Storage', icon: 'M4 6c0-4 16-4 16 0v12c0 4-16 4-16 0zM4 6c0 4 16 4 16 0M4 12c0 4 16 4 16 0', page: Storage },
  { id: 'credentials', name: 'Credentials', icon: 'M8 15a4 4 0 100-8 4 4 0 000 8zM12 11h9M18 11v4', page: Credentials },
  CONNECT,
  { id: 'reporting', name: 'Reporting', icon: 'M3 17l5-6 4 4 8-9M3 21h18', page: Reporting },
  HELP,
]
// Not in the menu: it opens by itself.
const INSTALL: Page = { id: 'install', name: 'Install halOS', icon: '', page: InstallPage }
// Only once adding machines is turned on.
const MACHINES: Page = { id: 'machines', name: 'Machines', icon: 'M4 5h16v5H4zM4 14h16v5H4zM8 7.5h.01M8 16.5h.01', page: MachinesPage }
const USER: Page[] = [CHAT, CONNECT, { id: 'access', name: 'My access', icon: 'M9 11a4 4 0 100-8 4 4 0 000 8zM2 21c0-4 3-6 7-6s7 2 7 6', page: MyAccess }, HELP]

const Logo = ({ today }: { today: Today | null }) => <svg width="28" height="28" viewBox="0 0 64 64" fill="none" aria-hidden="true"><path d="M17 9v46M17 42a12.5 12.5 0 0 1 25 0v13" stroke="currentColor" stroke-width="9" stroke-linecap="round" /><Halo today={today} /></svg>
export const Brand = ({ today = season(), greet }: { today?: Today | null; greet?: boolean }) => <div class="brand"><Logo today={today} /><div>halOS{greet && today && <Greeting today={today} />}</div></div>

export function App() {
  const s = useStore()
  const [error, setError] = useState('')
  const load = async () => {
    try { setSession(await get<Session>('/session')); setError('') } catch (e) { setError(explain(e)) }
  }
  useEffect(() => { load() }, [])
  useEffect(() => {
    if (!error || s.session) return
    const t = setInterval(load, 3000)
    return () => clearInterval(t)
  }, [error, s.session])

  const [to, code] = useRoute()
  if (to === 'keep' && code) return <Keep code={code} />
  if (s.power) return <PowerScreen />
  if (!s.session) return <main class="gate"><section class="pn c"><Brand />{error ? <><p role="alert">{error}</p><p class="mut">This page keeps trying by itself.</p></> : <p class="mut" role="status">Loading</p>}</section></main>
  if (to === 'invite' && code && s.session.state !== 'locked') return <><InvitePage code={code} /><AskHost /><Toasts /></>
  return <>{s.session.state === 'ready' ? isAdmin() ? <InstallFirst /> : <Frame /> : <Gate />}<AskHost /><Toasts /></>
}

/** The first page at a new address: tells halOS that it works. */
function Keep({ code }: { code: string }) {
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    keep(code).then((ok) => {
      if (!ok) return setFailed(true)
      say('The new address works')
      go('/system/network')
    })
  }, [code])
  return (
    <main class="gate"><section class="pn c"><Brand />
      {failed ? <><p role="alert">This change of address is over.</p><a href="#/system/network">Open halOS</a></> : <><p role="status">Keeping the new address</p><Bar part={null} label="Keeping the new address" /></>}
    </section></main>
  )
}

/** Who started halOS to install it gets to that page first. Not again in the same tab: they may want to look around. */
function InstallFirst() {
  const [looked, setLooked] = useState(false)
  useEffect(() => {
    get<Live>('/live').then((l) => { 
      if (!l.live || !l.install || sessionStorage.getItem('install-shown')) return
      sessionStorage.setItem('install-shown', '1')
      go('/install')
    }).catch(() => {}).finally(() => setLooked(true))
  }, [])
  return looked ? <Frame /> : <main class="gate"><p class="mut" role="status">Loading</p></main>
}

// ---- The chat panel: on wide screens only, and this browser remembers its width and whether it is open ----
const DOCK = matchMedia('(min-width: 1600px)')
const keptAs = (k: string) => { try { return localStorage.getItem(k) } catch { return null } }
const keepAs = (k: string, v: string) => { try { localStorage.setItem(k, v) } catch { /* private window */ } }
const limit = (n: number) => Math.round(Math.min(Math.max(n, 380), innerWidth * 0.45))

function useDock(allowed: boolean) {
  const [wide, setWide] = useState(DOCK.matches)
  const [open, setOpen] = useState(keptAs('chat-panel') !== 'hidden')
  const [width, setWidth] = useState(Number(keptAs('chat-width')) || 0) // 0: a share of the window
  const [, resized] = useState(0)
  useEffect(() => {
    const f = () => { setWide(DOCK.matches); resized(innerWidth) }
    addEventListener('resize', f)
    return () => removeEventListener('resize', f)
  }, [])
  const px = limit(width || Math.min(innerWidth * 0.26, 680))
  const shown = wide && open && allowed
  // On the root, because messages in the corner have to stay clear of the panel too.
  useLayoutEffect(() => { document.documentElement.style.setProperty('--dock', shown ? px + 'px' : '0px') }, [shown, px])
  return {
    shown, px,
    offer: wide && !open && allowed,
    toggle: (on: boolean) => { keepAs('chat-panel', on ? 'open' : 'hidden'); setOpen(on) },
    size: (n: number) => { const v = limit(n); keepAs('chat-width', String(v)); setWidth(v) },
  }
}

function Dock({ d }: { d: ReturnType<typeof useDock> }) {
  // Its width is set here too: the message box measures itself before --dock is set.
  return (
    <aside class="dock" aria-label="Chat" style={{ width: d.px + 'px' }}>
      <div class="grip" role="separator" tabIndex={0} aria-orientation="vertical" aria-label="Width of the chat panel" aria-valuenow={d.px} aria-valuemin={380} aria-valuemax={limit(Infinity)}
        onPointerDown={(e) => { e.preventDefault(); e.currentTarget.setPointerCapture(e.pointerId) }}
        onPointerMove={(e) => { if (e.currentTarget.hasPointerCapture(e.pointerId)) d.size(document.documentElement.clientWidth - e.clientX) }}
        onKeyDown={(e) => { const by = { ArrowLeft: 40, ArrowRight: -40 }[e.key]; if (by) { e.preventDefault(); d.size(d.px + by) } }} />
      <Chat dock={{ hide: () => d.toggle(false) }} />
    </aside>
  )
}

// ---- Every place in the menu, once. A new page is one line here; search and the sidebar follow. ----
const at = (group: string, p: Page): Place => ({ ...p, group })
const by = (id: string) => ADMIN.find((p) => p.id === id)!
const PLACES: Place[] = [
  at('', { ...by('dashboard'), name: 'Overview' }),
  at('Run', by('engines')), at('Run', by('models')), at('Run', by('benchmarks')),
  at('Share', CONNECT), at('Share', { ...by('credentials'), name: 'Users and keys' }),
  at('Machine', by('reporting')), at('Machine', by('storage')),
  at('Machine', { id: 'logs', name: 'Logs', icon: 'M5 6h14M5 12h14M5 18h9', page: () => <LogsPanel /> }),
  at('Machine', { id: 'selftest', name: 'Self-test', icon: 'M5 13l4 4L19 7', page: () => <SelfTestPanel /> }),
  at('', HELP),
]
const CHATS: Record<string, string> = { artifacts: 'Artifacts', memories: 'Memories', pictures: 'Pictures', sounds: 'Music & sounds', speech: 'Speech', '3d': '3D models', comfyui: 'ComfyUI', agentworld: 'Agent World' }

function Frame() {
  const s = useStore()
  const route = useRoute()
  const [menu, setMenu] = useState(false)
  const [search, setSearch] = useState(false)
  const admin = isAdmin()
  // The settings window lies over the page you were on.
  // Logs and the self-test were tabs of the old System page.
  const moved = admin && route[0] === 'system' ? own<string>({ logs: 'logs', test: 'selftest' }, route[1]) : undefined
  useLayoutEffect(() => { if (moved) location.replace('#/' + moved) }, [moved])
  const section = admin && !moved ? sectionOf(route) : null
  const under = useRef<string[]>([])
  if (section === null) under.current = route
  const [first = '', ...sub] = section === null ? route : under.current
  let places = admin ? PLACES : [at('', CONNECT), at('', USER.find((p) => p.id === 'access')!), at('', HELP)]
  if (admin && s.session!.machines) places = places.flatMap((p) => (p.id === 'storage' ? [at('Machine', MACHINES), p] : [p]))
  const mode = first === 'chat' || (!admin && !first) ? 'chat' : 'server'
  const chat = at('', CHAT)
  const page: Place = mode === 'chat' ? chat : admin && first === INSTALL.id ? at('', INSTALL) : places.find((p) => p.id === first) ?? places[0]
  const inEngine = page.id === 'engines' && sub[0]
  const title = inEngine ? s.overview?.engines.find((e) => e.id === sub[0])?.name ?? 'Halogen' : mode === 'chat' ? own(CHATS, sub[0]) ?? 'Chat' : page.name
  const lastServer = useRef('dashboard')
  if (mode === 'server') lastServer.current = [first, ...sub].join('/') || (admin ? 'dashboard' : 'connect')
  const shown = useRef('')
  useEffect(() => {
    document.title = title + ' | ' + s.session!.hostname
    setMenu(false)
    if (shown.current && shown.current !== title) scrollTo(0, 0)
    shown.current = title
  }, [title])
  useEffect(() => {
    const k = (e: KeyboardEvent) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); setSearch((v) => !v) } }
    addEventListener('keydown', k)
    return () => removeEventListener('keydown', k)
  }, [])
  const Body = inEngine ? Halogen : mode === 'chat' ? own<ComponentType<any>>({ artifacts: Artifacts, memories: Memories, pictures: Pictures, sounds: Sounds, speech: Speech, comfyui: ComfyUI, ...(admin ? { agentworld: AgentWorld } : {}) }, sub[0]) ?? Talk : page.page
  const [, again] = useState(0)
  const today = season()
  const dock = useDock(mode === 'server' && page !== INSTALL)
  const done = () => setMenu(false)
  let group = ''
  return (
    <div class="app">
      <nav class="nav" aria-label="Main">
        <div class="bar1"><Brand today={today} greet />{mode === 'chat' && !own(CHATS, sub[0]) && <button type="button" class="ib phone" aria-label="New chat" title="New chat" onClick={() => { newChat(); done() }}><I d={ICON.plus} s={18} /></button>}<button type="button" class="ib find" aria-label="Find a page or setting" title="Find a page or setting (Ctrl K)" onClick={() => setSearch(true)}><I d={ICON.search} s={18} /></button><button type="button" class="b menu" aria-expanded={menu} onClick={() => setMenu(!menu)}>Menu</button></div>
        <div class="doing-phone"><Doing picked={done} /></div>
        <div class={'links' + (menu ? ' open' : '')}>
          <div class="modes" role="group" aria-label="Part of halOS">
            <a href="#/chat" aria-current={mode === 'chat' ? 'true' : undefined} onClick={done}>Chat</a>
            <a href={'#/' + lastServer.current} aria-current={mode === 'server' ? 'true' : undefined} onClick={done}>{admin ? 'Server' : 'Account'}</a>
          </div>
          <button type="button" class="findbox" aria-label="Find a page or setting" onClick={() => setSearch(true)}><I d={ICON.search} s={15} /><span>Find anything</span>{/Mac|iP(hone|ad)/.test(navigator.platform) ? <kbd>⌘</kbd> : <kbd>Ctrl</kbd>}<kbd>K</kbd></button>
          <div class="scroller">
            {mode === 'chat' ? <ChatSide sub={sub} picked={done} /> : places.map((p) => {
              const head = p.group !== group; group = p.group
              return <>{head && <h3 key={'h' + p.group}>{p.group}</h3>}<a key={p.id} href={'#/' + p.id} class={'item' + (p.id === page.id ? ' on' : '')} aria-current={p.id === page.id ? 'page' : undefined} onClick={done}><I d={p.icon} />{p.name}</a></>
            })}
            {today && <Falling key={today.id} today={today} />}
          </div>
          <Doing picked={done} />
          <MachineCard report={<>{admin ? <AdminReport /> : <Report />}<Source /></>} />
        </div>
      </nav>
      <main class="main">
        <NexusNote />
        <div class="head">
          <h1 tabIndex={-1}>{inEngine && <><a href="#/engines">Engines</a><span class="mut"> / </span></>}{title}</h1>
          {page !== HELP && <a class="about" href={'#/help/' + helpFor([first, ...sub])} title={'Help about ' + title} aria-label={'Help about ' + title}>?</a>}
          <Tools chat={dock.offer ? () => dock.toggle(true) : undefined} seasonal={() => again((n) => n + 1)} />
        </div>
        <div class={'body ' + (mode === 'server' ? 'p-' + page.id : own(CHATS, sub[0]) ? 'p-' + sub[0] : 'chatbody')}>
          {page !== INSTALL && section === null && <Tour />}
          {admin && page !== INSTALL && mode === 'server' && <LivePanel />}
          {mode === 'chat' && s.session!.open && <p class="mut sm">No password is set, so everybody on your network can use and change this halOS.</p>}
          {admin && s.session!.works_for && <WorkerNote lead={s.session!.works_for} />}
          <Body key={mode === 'server' ? page.id : mode + (sub[0] ?? '')} sub={sub} />
        </div>
      </main>
      {dock.shown && <Dock d={dock} />}
      {section !== null && <Settings id={section} close={() => go('/' + (under.current.join('/') || 'dashboard'))} />}
      {search && <Palette places={places} close={() => setSearch(false)} />}
      {s.lost && <div class="lost" role="status"><span class="spin" />Reconnecting to halOS</div>}
    </div>
  )
}

/** halOS's code on GitHub. The mark is drawn here, since the page loads nothing from outside. */
function Source() {
  return (
    <a class="b" href="https://github.com/n4berius/halOS" target="_blank" rel="noreferrer" title="halOS on GitHub">
      <svg width="20" height="20" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8z" /></svg>
      <span class="vh">halOS on GitHub, in a new tab</span>
    </a>
  )
}

/** Opens a new issue on GitHub. Issues are public, so it fills in versions and hardware only, never names, addresses or logs. */
function Report({ machine }: { machine?: System }) {
  const { session, overview } = useStore()
  const body = [
    '**What happened?**', '', '', '**What did you expect?**', '', '',
    '<!-- Everyone can read this page. Leave out passwords, API keys, names and addresses. -->', '',
    '- halOS ' + session!.version,
    ...(overview?.engines ?? []).map((e) => `- ${e.name} ${e.version}`),
    ...(machine ? [`- ${machine.name}, ${machine.chip}, ${machine.memory_gib} GB`] : []),
  ].join('\n')
  return <a class="b" href={'https://github.com/n4berius/halOS/issues/new?body=' + encodeURIComponent(body)} target="_blank" rel="noreferrer">Report an issue<span class="vh"> on GitHub, in a new tab</span></a>
}
function AdminReport() {
  const { data } = useGet<System>('/system')
  return <Report machine={data ?? undefined} />
}

function Tools({ chat, seasonal }: { chat?: () => void; seasonal: () => void }) {
  const s = useStore()
  const [festive, setFestive] = useSeasonal(seasonal)
  const [open, setOpen] = useState<'' | 'jobs' | 'alerts' | 'me'>('')
  const [password, setPassword] = useState(false)
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const out = (e: Event) => { if (!box.current?.contains(e.target as Node)) setOpen('') }
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') setOpen('') }
    const nav = () => setOpen('')
    addEventListener('pointerdown', out)
    addEventListener('keydown', esc)
    addEventListener('hashchange', nav)
    return () => { removeEventListener('pointerdown', out); removeEventListener('keydown', esc); removeEventListener('hashchange', nav) }
  }, [open])
  const o = s.overview
  const running = activeJobs(o)
  const finished = (o?.jobs ?? []).filter((j) => !running.includes(j)).slice(0, 6)
  const alerts = o?.alerts ?? []
  const button = (id: typeof open, name: string, n?: number, kind?: 'in2' | 'wa') => (
    <button type="button" class="b" aria-expanded={open === id} onClick={() => setOpen(open === id ? '' : id)}>{name}{n !== undefined && <Chip kind={n ? kind : ''}>{n}</Chip>}</button>
  )
  return (
    <div class="r tools" ref={box}>
      {isAdmin() && button('jobs', 'Jobs', running.length, 'in2')}
      {isAdmin() && button('alerts', 'Alerts', alerts.length, 'wa')}
      {chat && <button type="button" class="b" onClick={chat}>Show chat</button>}
      {open === 'jobs' && <section class="pn c pop"><h2>Jobs</h2>
        {!running.length && <p class="mut">Nothing is running.</p>}
        {running.map((j) => <div key={j.id} class="c tight"><div class="r nw"><b class="fill">{j.title}</b><span class="mut sm">{j.state === 'paused' ? 'Paused' : part(j) === null ? bytes(j.done) : Math.floor(part(j)! * 100) + '%'}</span></div><Bar part={part(j)} label={j.title} />{j.message && <span class="mut sm">{j.message}</span>}</div>)}
        {finished.length > 0 && <><h3>Finished</h3>{finished.map((j) => <div key={j.id} class="r nw sm"><span class="fill">{j.title}</span><span class="mut">{j.state === 'done' ? 'Done' : j.state === 'failed' ? 'Failed' : 'Cancelled'}</span></div>)}</>}
        <a href="#/models/downloads">See all downloads</a>
      </section>}
      {open === 'alerts' && <section class="pn c pop"><h2>Alerts</h2>{alerts.length ? <Alerts /> : <p class="mut">All clear.</p>}</section>}
      {open === 'me' && <section class="pn c pop" style={{ maxWidth: '300px' }}>
        <div><b>{s.session!.user?.name}</b><div class="mut sm">{isAdmin() ? 'Admin' : 'User'}</div></div>
        {isMain() && <button type="button" class="b" onClick={() => { setOpen(''); startTour() }}>Take the tour</button>}
        <button type="button" class="b" onClick={() => { setOpen(''); setPassword(true) }}>{s.session!.open ? 'Choose a password' : 'Change password'}</button>
        <div class="r nw"><div class="fill">Seasonal touches<div class="mut sm">Small decorations on a few days of the year. Only in this browser.</div></div><Toggle on={festive} label="Seasonal touches" set={setFestive} /></div>
        {!s.session!.open && <Btn run={signOut}>Sign out</Btn>}
      </section>}
      {password && <Dialog title={s.session!.open ? 'Choose a password' : 'Change your password'} close={() => setPassword(false)}><Account cancel={() => setPassword(false)} /></Dialog>}
    </div>
  )
}

export function Alerts() {
  const { overview } = useStore()
  return (
    <div class="rows">{(overview?.alerts ?? []).map((a) => (
      <div key={a.id} class="r">
        <div class="grow">{a.level === 'error' && <><Chip kind="er">Problem</Chip> </>}{a.level === 'warning' && <><Chip kind="wa">Warning</Chip> </>}<b>{a.title}</b><p class="mut sm">{a.text}</p></div>
        <div class="r">{a.link && <button type="button" class="b" onClick={() => go(a.link!)}>Open</button>}{a.ask ? [true, false].map((yes) => <Btn key={String(yes)} label={(yes ? 'Yes, ' : 'No, ') + a.title} run={async () => { await post('/usage/answer', { id: a.ask, yes }); await refresh(); say(yes ? 'The limit starts again from nothing' : 'Answered with no') }}>{yes ? 'Yes' : 'No'}</Btn>)
          : <Btn run={async () => { await post('/alerts/' + encodeURIComponent(a.id) + '/dismiss'); await refresh() }}>Dismiss</Btn>}</div>
      </div>
    ))}</div>
  )
}

function PowerScreen() {
  const { power } = useStore()
  const [down, setDown] = useState(false)
  useEffect(() => {
    let seenDown = false
    const from = Date.now()
    const t = setInterval(async () => {
      try {
        const x = await get<Session>('/session')
        if (!seenDown && Date.now() - from < 90000) return
        clearInterval(t)
        set({ power: null, overview: null, lost: false })
        setSession(x)
        if (x.state === 'ready') say('halOS is back')
      } catch { seenDown = true; setDown(true) }
    }, 2000)
    return () => clearInterval(t)
  }, [])
  const restart = power === 'restart'
  return (
    <main class="gate"><section class="pn c" role="status"><Brand />
      <h1>{restart ? 'Restarting' : down ? 'This machine is off' : 'Shutting down'}</h1>
      <p class="mut">{restart ? 'This takes a minute or two. This page opens again by itself.' : down ? 'Press its power button to start it again. This page then opens by itself.' : 'Wait a moment before you unplug it.'}</p>
      {(restart || !down) && <Bar part={null} label={restart ? 'Restarting' : 'Shutting down'} />}
    </section></main>
  )
}
