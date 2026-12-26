// The Chat page. halOS is there for its language models first, so whatever else a model here can make
// gets a section beside the chat and no place of its own in the menu.
import type { ComponentType } from 'preact'
import type { Overview } from '../api'
import { isAdmin, useStore } from '../store'
import { Tabs } from '../ui'
import { Artifacts } from './artifacts'
import { Chat } from './chat'
import { Pictures } from './pictures'
import { Sounds, SPEECH } from './sounds'
import { Speech } from './speech'

/** `works`: a model for it is here. Only an admin can download one, so others see a section only then. */
interface Side { id: string; name: string; page: ComponentType; works: (o: Overview | null) => boolean }
const SIDES: Side[] = [
  { id: 'pictures', name: 'Pictures', page: Pictures, works: (o) => !!o?.images.length },
  { id: 'sounds', name: 'Music & sounds', page: Sounds, works: (o) => !!o?.audio.some((m) => !SPEECH.includes(m.makes)) },
  { id: 'speech', name: 'Speech', page: Speech, works: (o) => !!o?.audio.some((m) => SPEECH.includes(m.makes)) },
  // Always there: a reply in Chat can be saved as a document.
  { id: 'artifacts', name: 'Artifacts', page: Artifacts, works: () => true },
]

export function Talk({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  const sides = SIDES.filter((x) => isAdmin() || x.works(overview))
  const side = sides.find((x) => x.id === sub[0])
  const Body = side?.page ?? Chat
  return (
    <>
      <Tabs base="/chat" now={side?.id ?? 'messages'} label="Chat sections" items={[['messages', 'Chat'], ...sides.map((x): [string, string] => [x.id, x.name])]} />
      <Body />
    </>
  )
}
