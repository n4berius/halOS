// What the built-in help holds and where the tour goes. No elements here, so that `npm test` can read it.
// The help texts are the files in docs/help, which GitHub shows too.
import { own } from './path.ts'

/** The articles in the order of the list. `users`: also for people without admin rights. */
export const ARTICLES: { id: string; users?: boolean }[] = [
  { id: 'first-steps' }, { id: 'models' }, { id: 'chat', users: true }, { id: 'pictures', users: true }, { id: 'sounds', users: true }, { id: '3d', users: true }, { id: 'speech', users: true }, { id: 'artifacts', users: true }, { id: 'memories', users: true }, { id: 'web', users: true }, { id: 'library-docs', users: true }, { id: 'comfyui' }, { id: 'agent-world' }, { id: 'engine' }, { id: 'benchmarks' }, { id: 'apps', users: true },
  { id: 'people' }, { id: 'sign-in', users: true }, { id: 'network' }, { id: 'proxy' }, { id: 'machines' }, { id: 'updates' }, { id: 'backups' }, { id: 'folding' }, { id: 'monitoring' }, { id: 'alerts' }, { id: 'problems' },
]

/** The article that explains a page, from the address in the bar. */
export function helpFor([page, sub]: string[]): string {
  if (page === 'system') return own<string>({ updates: 'updates', network: 'network', signin: 'sign-in', alerts: 'alerts', backup: 'backups', logs: 'problems' }, sub) ?? 'monitoring'
  if (page === 'chat' && sub === 'pictures') return 'pictures'
  if (page === 'chat' && sub === 'sounds') return 'sounds'
  if (page === 'chat' && sub === 'speech') return 'speech'
  if (page === 'chat' && sub === '3d') return '3d'
  if (page === 'chat' && sub === 'artifacts') return 'artifacts'
  if (page === 'chat' && sub === 'comfyui') return 'comfyui'
  if (page === 'chat' && sub === 'agentworld') return 'agent-world'
  if ((page === 'chat' || page === 'connect') && sub === 'memories') return 'memories'
  if ((page === 'connect' || page === 'settings') && sub === 'web') return 'web'
  if ((page === 'connect' || page === 'settings') && sub === 'docs') return 'library-docs'
  const by: Record<string, string> = {
    dashboard: 'first-steps', chat: 'chat', engines: 'engine', models: 'models', storage: 'monitoring', credentials: 'people',
    benchmarks: 'benchmarks', connect: 'apps', machines: 'machines', reporting: 'monitoring', logs: 'problems', selftest: 'monitoring',
    access: 'sign-in', install: 'first-steps',
  }
  return own(by, page) ?? 'first-steps'
}

export interface Step {
  id: string
  page: string // the route it is about
  target: string // the data-tour attribute of what it points at
  title: string
  text: string
  help: string // an article
}

/** From an empty machine to a first answer, then what matters next. */
export const TOUR: Step[] = [
  { id: 'welcome', page: '/dashboard', target: 'status', title: 'Welcome to halOS', help: 'first-steps', text: 'This short tour takes you to a first answer in Chat, then shows what to set up next. It stays at the top while you use the pages, and you can skip it at any time.' },
  { id: 'model', page: '/models/get', target: 'models', title: 'Pick a model', help: 'models', text: 'A model is what answers you. These suit this machine, best match first. Choose Download on one. It can take a while, and you can go on with the tour.' },
  { id: 'start', page: '/dashboard', target: 'status', title: 'Start it', help: 'engine', text: 'When the download is finished, choose “Use this model” here. The first start can take several minutes.' },
  { id: 'chat', page: '/chat', target: 'chat', title: 'Ask it something', help: 'chat', text: 'Write a message and press Send. Your chats stay on this machine, and other users don’t see them.' },
  { id: 'recovery', page: '/settings/backup', target: 'recovery', title: 'Save your recovery key', help: 'backups', text: 'It opens your settings if this machine can’t. Create it and keep it somewhere else. It is shown only once.' },
  { id: 'updates', page: '/settings/updates', target: 'updates', title: 'Updates', help: 'updates', text: 'New versions wait for you. You can go back to the one before. Security patches can install by themselves, if you turn that on.' },
  { id: 'people', page: '/credentials/users', target: 'users', title: 'People and limits', help: 'people', text: 'Give each person their own sign-in, and set how much they may use.' },
  { id: 'https', page: '/settings/https', target: 'https', title: 'HTTPS', help: 'network', text: 'It encrypts what you type on your network, and passkeys need it. You need a name from a domain of your own, or a free one.' },
  { id: 'backup', page: '/settings/backup', target: 'backup', title: 'Back up your settings', help: 'backups', text: 'One file with your settings, users and keys, locked with a password. It can go to another computer by itself.' },
  { id: 'done', page: '/help', target: 'tour-again', title: 'That’s the tour', help: 'first-steps', text: 'Help explains every part, also without internet. Each page has a Help link at the top, and you can take this tour again from here.' },
]
