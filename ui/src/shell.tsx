// The new frame: one registry of places, a sidebar with groups, Chat / Server modes, a settings window and search.
import { makersFor } from './pick'
import type { ComponentChildren, ComponentType } from 'preact'
import { useEffect, useRef, useState } from 'preact/hooks'
import type { Overview, SavedChat, System } from './api'
import { own } from './path'
import { ask, useGet, useStore, isAdmin, signOut, theEngine } from './store'
import { useTheme } from './theme'
import { useSeasonal } from './seasonal'
import { Toggle, Toasts, Wait, Btn, Dialog } from './ui'
import { FoldingPanel } from './pages/folding'
import { Account } from './pages/account'
import { deleteChat, deleteChats, openChat, newChat } from './pages/chat'
import { AutoBackupPanel, BackupPanel } from './pages/backup'
import { HttpsPanel } from './pages/https'
import { NexusNote, PoolPanel } from './pages/machines'
import { ProxyPanel } from './pages/proxy'
import { MailPanel } from './pages/mail'
import { NetworkPanel } from './pages/network'
import { PhonePanel } from './pages/phone'
import { WebhookPanel } from './pages/webhook'
import { SignInPanel } from './pages/signin'
import { GlancePanel } from './pages/core'
import { SshPanel } from './pages/ssh'
import { PowerPanel, UpdatesPanel } from './pages/updates'
import { About, PowerOff, Recovery } from './pages/system'
import { ChipsPanel } from './pages/chips'
import { WebPanel } from './pages/web'
import { DocsPanel } from './pages/docs'
import { Tour, startTour, isMain } from './tour'

export const I = ({ d, s = 16 }: { d: string; s?: number }) => <svg width={s} height={s} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={d} /></svg>
export const ICON = {
  search: 'M11 18a7 7 0 100-14 7 7 0 000 14zM20 20l-4-4', gear: 'M4 6h10M18 6h2M4 12h2M10 12h10M4 18h10M18 18h2M16 4v4M8 10v4M16 16v4',
  plus: 'M12 5v14M5 12h14', globe: 'M12 3a9 9 0 100 18 9 9 0 000-18zM3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18', chat: 'M4 5h16v11h-9l-5 4v-4H4z', server: 'M4 5h16v5H4zM4 14h16v5H4zM8 7.500h.01M8 16.500h.01',
  artifacts: 'M6 3h9l4 4v14H6zM14 3v5h5', mesh: 'M12 3l8 4.500v9L12 21l-8-4.500v-9zM4 7.500l8 4.500 8-4.500M12 12v9', comfyui: 'M4 4h6v6H4zM14 14h6v6h-6zM10 7h4a3 3 0 013 3v4', memories: 'M6 3h12v18l-6-4-6 4z', pictures: 'M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15.500 9.500h.01', sounds: 'M9 18V6l10-2v11M9 18a2.500 2.500 0 11-5 0 2.500 2.500 0 015 0zM19 15a2.500 2.500 0 11-5 0 2.500 2.500 0 015 0z', speech: 'M12 4a3 3 0 00-3 3v5a3 3 0 006 0V7a3 3 0 00-3-3zM6 11a6 6 0 0012 0M12 17v3', folder: 'M3 6h7l2 2h9v11H3z',
}

export interface Place { id: string; name: string; icon: string; group: string; page: ComponentType<{ sub: string[] }> }

/** The settings, each in one place. A new setting is one line here. */
interface Section { id: string; name: string; group: string; words: string; body: ComponentType }
function AboutSection() { const { data, error, reload } = useGet<System>('/system', '', 60000); return data ? <About s={data} /> : <Wait error={error} retry={reload} /> }
/** How halOS looks in this browser. Standard users find the same two in the menu at the foot of the sidebar. */
function Looks() {
  const [dark, flip] = useTheme()
  const [festive, setFestive] = useSeasonal(() => {})
  return (
    <>
      <div class="set"><div>Dark colors<div class="mut sm">Only in this browser.</div></div><Toggle on={dark} label="Dark colors" set={flip} /></div>
      <div class="set"><div>Seasonal touches<div class="mut sm">Small decorations on a few days of the year.</div></div><Toggle on={festive} label="Seasonal touches" set={setFestive} /></div>
    </>
  )
}
function Look() {
  return (
    <section class="pn c"><h2>Appearance</h2>
      <Looks />
      {isMain() && <button type="button" class="b" onClick={() => startTour()}>Take the tour again</button>}
    </section>
  )
}
function BackupSection() {
  const { data: s } = useGet<System>('/system', '', 60000)
  const name = s?.hostname ?? 'halos'
  return <><Recovery name={name} /><BackupPanel name={name} /><AutoBackupPanel /><section class="pn c"><h2>If you lose access</h2><p class="mut lead">Plug in a screen and keyboard. The menu on the machine can fix the network, set a new halos_admin password, remove its passkeys and restart it.</p></section></>
}
export const SECTIONS: Section[] = [
  { id: 'about', group: 'This machine', name: 'About', words: 'processor memory gpu npu version address name', body: AboutSection },
  { id: 'chips', group: 'This machine', name: 'GPU and NPU', words: 'iommu npu gpu graphics', body: ChipsPanel },
  { id: 'appearance', group: 'This machine', name: 'Appearance', words: 'theme dark light seasonal tour', body: Look },
  { id: 'updates', group: 'This machine', name: 'Updates', words: 'version release engine update', body: () => <UpdatesPanel /> },
  { id: 'power', group: 'This machine', name: 'Power', words: 'restart shut down performance quiet balanced watts', body: () => <><PowerPanel /><PowerOff /></> },
  { id: 'folding', group: 'This machine', name: 'Folding@home', words: 'folding research idle donate science', body: () => <FoldingPanel /> },
  { id: 'web', group: 'Apps', name: 'Web search', words: 'internet search scrape read pages agent brave tavily searxng', body: WebPanel },
  { id: 'docs', group: 'Apps', name: 'Library docs', words: 'documentation context7 mcp agent api reference libraries', body: DocsPanel },
  { id: 'network', group: 'Network', name: 'Network and address', words: 'ip dns hostname port bond wifi', body: () => <NetworkPanel /> },
  { id: 'https', group: 'Network', name: 'HTTPS', words: 'certificate lets encrypt tls domain', body: () => <HttpsPanel /> },
  { id: 'proxy', group: 'Network', name: 'Reverse proxy', words: 'forwarded headers nginx caddy traefik', body: () => <ProxyPanel /> },
  { id: 'ssh', group: 'Network', name: 'SSH', words: 'terminal keys remote', body: () => <SshPanel /> },
  { id: 'machines', group: 'Network', name: 'Other machines', words: 'cluster worker lead join link', body: () => <PoolPanel /> },
  { id: 'signin', group: 'Security', name: 'Sign-in', words: 'passkey totp code sign-in page show machine', body: () => <><SignInPanel /><GlancePanel /></> },
  { id: 'password', group: 'Security', name: 'Your password', words: 'change password passkey account', body: () => <section class="pn c"><h2>Change your password</h2><Account /></section> },
  { id: 'backup', group: 'Security', name: 'Backup and recovery', words: 'recovery key restore settings file smb nfs', body: BackupSection },
  { id: 'alerts', group: 'Alerts', name: 'Where alerts go', words: 'phone ntfy email mail webhook notifications', body: () => <><PhonePanel /><MailPanel /><WebhookPanel /></> },
]
/** Old addresses (#/system/backup) keep working. */
const OLD: Record<string, string> = { general: 'about', updates: 'updates', network: 'network', signin: 'signin', alerts: 'alerts', backup: 'backup' }
export const sectionOf = (r: string[]) => r[0] === 'settings' ? r[1] ?? '' : r[0] === 'system' ? own(OLD, r[1]) ?? 'about' : null

const found = (s: { name: string; words?: string }, q: string) => (s.name + ' ' + (s.words ?? '')).toLowerCase().includes(q.trim().toLowerCase())

export function Settings({ id, close }: { id: string; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  const [q, setQ] = useState('')
  useEffect(() => { ref.current?.showModal() }, [])
  const list = SECTIONS.filter((s) => found(s, q))
  const now = SECTIONS.find((s) => s.id === id)
  const show = now ?? SECTIONS[0]
  const Body = show.body
  let group = ''
  return (
    <dialog ref={ref} class={'settings' + (now ? ' picked' : '')} aria-label="Settings" onCancel={(e) => { e.preventDefault(); close() }}>
      <header><b class="fill">Settings</b><button type="button" class="ib" aria-label="Close" onClick={close}>✕</button></header>
      <div class="sbody">
        <nav aria-label="Settings sections">
          <input class="in" type="search" placeholder="Search settings" aria-label="Search settings" value={q} onInput={(e) => setQ(e.currentTarget.value)} />
          {list.map((s) => { const head = s.group !== group; group = s.group; return <>{head && <h3>{s.group}</h3>}<a key={s.id} href={'#/settings/' + s.id} aria-current={s === show ? 'page' : undefined}>{s.name}</a></> })}
          {!list.length && <p class="mut sm">Nothing matches.</p>}
        </nav>
        <div class="scontent"><a class="back" href="#/settings">‹ All settings</a><NexusNote /><Tour /><Body key={show.id} /></div>
      </div>
      {/* The window lies over the page, so messages are said inside it too. */}
      <Toasts />
    </dialog>
  )
}

/** Ctrl K: every page and setting, from the same lists as the menus. */
export function Palette({ places, close }: { places: Place[]; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  const [q, setQ] = useState('')
  const [at, setAt] = useState(0)
  useEffect(() => { ref.current?.showModal() }, [])
  const all = [
    ...places.map((p) => ({ name: p.name, where: p.group || 'Server', href: '#/' + p.id, words: '' })),
    { name: 'New chat', where: 'Chat', href: '#/chat', words: 'message ask' },
    ...(isAdmin() ? SECTIONS.map((s) => ({ name: s.name, where: 'Settings', href: '#/settings/' + s.id, words: s.words })) : []),
  ]
  const list = all.filter((s) => found(s, q)).slice(0, 9)
  const pick = (href: string) => { close(); location.hash = href }
  return (
    <dialog ref={ref} class="palette" aria-label="Search" onCancel={(e) => { e.preventDefault(); close() }} onClick={(e) => { if (e.target === ref.current) close() }}>
      <input class="in" autofocus type="search" aria-label="Search pages and settings" placeholder="Go to a page or a setting" value={q} onInput={(e) => { setQ(e.currentTarget.value); setAt(0) }}
        onKeyDown={(e) => { if (e.key === 'ArrowDown') { e.preventDefault(); setAt(Math.min(at + 1, list.length - 1)) } if (e.key === 'ArrowUp') { e.preventDefault(); setAt(Math.max(at - 1, 0)) } if (e.key === 'Enter' && list[at]) pick(list[at].href) }} />
      <ul>{list.map((x, i) => <li key={x.href + x.name}><button type="button" class={i === at ? 'on' : ''} onClick={() => pick(x.href)}><span class="fill">{x.name}</span><span class="mut sm">{x.where}</span></button></li>)}</ul>
      {!list.length && <p class="mut sm">Nothing matches.</p>}
    </dialog>
  )
}

const SIDE: [string, string, string, (o: Overview | null) => boolean][] = [
  ['artifacts', 'Artifacts', ICON.artifacts, () => true],
  ['memories', 'Memories', ICON.memories, () => true],
  ['pictures', 'Pictures', ICON.pictures, (o) => !!makersFor(o?.makers, 'pictures').length],
  ['sounds', 'Music & sounds', ICON.sounds, (o) => !!makersFor(o?.makers, 'music', 'sounds').length],
  ['3d', '3D models', ICON.mesh, (o) => !!makersFor(o?.makers, 'mesh').length],
  ['speech', 'Speech', ICON.speech, (o) => !!makersFor(o?.makers, 'speak', 'transcribe').length],
  ['agentworld', 'Agent World', ICON.globe, () => false],
  ['comfyui', 'ComfyUI', ICON.comfyui, (o) => !!o?.comfyui],
]

export function ChatSide({ sub, picked }: { sub: string[]; picked: () => void }) {
  const { overview } = useStore()
  const { data, reload } = useGet<SavedChat[]>('/chats', '', 5000)
  const [q, setQ] = useState('')
  return (
    <>
      <a class="item new" href="#/chat" onClick={() => { newChat(); picked() }}><I d={ICON.plus} />New chat</a>
      {SIDE.filter((x) => x[0] === 'comfyui' ? x[3](overview) : isAdmin() || x[3](overview)).map(([id, name, icon]) => <a key={id} class={'item' + (sub[0] === id ? ' on' : '')} aria-current={sub[0] === id ? 'page' : undefined} href={'#/chat/' + id} onClick={picked}><I d={icon} />{name}</a>)}
      <h3>Recent</h3>
      {(data?.length ?? 0) > 5 && <input class="in" type="search" placeholder="Search chats" aria-label="Search chats" value={q} onInput={(e) => setQ(e.currentTarget.value)} />}
      {(data ?? []).filter((c) => c.title.toLowerCase().includes(q.toLowerCase())).map((c) => <div key={c.id} class="pastrow">
        <a class="item past" href="#/chat" title={c.title} onClick={() => { openChat(c).then(reload); picked() }}><span>{c.title}</span></a>
        <button type="button" class="ib" aria-label={'Delete ' + c.title} title="Delete this chat" onClick={() => ask({ title: 'Delete this chat?', text: c.title, ok: 'Delete', danger: true, run: async () => { await deleteChat(c.id); reload() } })}>✕</button>
      </div>)}
      {!!data?.length && <button type="button" class="item mut" onClick={() => ask({ title: 'Delete all your chats?', text: 'They can’t be brought back.', ok: 'Delete all', danger: true, run: async () => { await deleteChats(data.map((c) => c.id)); reload() } })}>Delete all chats</button>}
      {data && !data.length && <p class="mut sm none">Your chats show here.</p>}
    </>
  )
}

/** What goes on beside the chat, each a link to its page. Downloads and updates are under Jobs. */
export function Doing({ picked }: { picked?: () => void }) {
  const { overview } = useStore()
  const rows = overview?.going ?? []
  if (!rows.length) return null
  return (
    <ul class="doing" aria-label="Going on now">
      {rows.map((r) => <li key={r.name}><a href={'#/' + r.page} onClick={picked}>
        <span class="beat" aria-hidden="true" /><b>{r.name}</b><span class="mut">{r.what}</span>
        {r.part !== null && <i style={{ '--part': r.part }} aria-hidden="true" />}
      </a></li>)}
    </ul>
  )
}

/** The machine at the foot of the sidebar: what runs, and everything about you. */
export function MachineCard({ report }: { report: ComponentChildren }) {
  const s = useStore()
  const [open, setOpen] = useState(false)
  const [password, setPassword] = useState(false)
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const out = (e: Event) => { if (!box.current?.contains(e.target as Node)) setOpen(false) }
    const nav = () => setOpen(false)
    addEventListener('pointerdown', out); addEventListener('hashchange', nav)
    return () => { removeEventListener('pointerdown', out); removeEventListener('hashchange', nav) }
  }, [open])
  const e = theEngine(s.overview)
  const dot = e?.state === 'running' ? 'ok' : e?.state === 'failed' ? 'er' : e?.state === 'starting' || e?.state === 'installing' ? 'wa' : ''
  return (
    <div class="machine" ref={box}>
      {open && <div class="menu-pop">
        <div class="mut sm">{s.session!.user?.name} · halOS {s.session!.version}</div>
        <button type="button" class="item" onClick={() => { setOpen(false); setPassword(true) }}>{s.session!.open ? 'Choose a password' : 'Change password'}</button>
        {!isAdmin() && <Looks />}
        {isMain() && <button type="button" class="item" onClick={() => { setOpen(false); startTour() }}>Take the tour</button>}
        {report}
        {!s.session!.open && <Btn run={signOut}>Sign out</Btn>}
      </div>}
      <button type="button" class="who" aria-label="Account" title={"Account and " + s.session!.hostname} aria-expanded={open} onClick={() => setOpen(!open)}>
        <span class={'dot ' + dot} />
        <span class="fill"><b>{s.session!.hostname}</b><span class="mut">{e?.state === 'running' ? e.model?.name : e?.state === 'asleep' ? 'Model asleep' : e?.model ? 'Model not running' : 'No model yet'}</span></span>
      </button>
      {isAdmin() && <a class="ib" href="#/settings" aria-label="Settings" title="Settings"><I d={ICON.gear} s={18} /></a>}
      {password && <Dialog title="Change your password" close={() => setPassword(false)}><Account cancel={() => setPassword(false)} /></Dialog>}
    </div>
  )
}
