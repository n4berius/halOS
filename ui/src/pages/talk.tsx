// The Chat page. halOS is there for its language models first, so whatever else a model here can make
// gets a section beside the chat and no place of its own in the menu.
import type { ComponentType } from 'preact'
import type { Overview } from '../api'
import { isAdmin, theEngine, useStore } from '../store'
import { Tabs } from '../ui'
import { Chat } from './chat'
import { Sounds } from './sounds'

/** `works`: the engine and the chosen model can do it. Only an admin can switch models, so others see a section only then. */
interface Side { id: string; name: string; page: ComponentType; works: (o: Overview | null) => boolean }
const SIDES: Side[] = [
  { id: 'sounds', name: 'Music & sounds', page: Sounds, works: (o) => { const e = theEngine(o); return !!e?.audio && !!e.model?.makes } },
]

export function Talk({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  const sides = SIDES.filter((x) => isAdmin() || x.works(overview))
  const side = sides.find((x) => x.id === sub[0])
  const Body = side?.page ?? Chat
  return (
    <>
      {sides.length > 0 && <Tabs base="/chat" now={side?.id ?? 'messages'} label="Chat sections" items={[['messages', 'Chat'], ...sides.map((x): [string, string] => [x.id, x.name])]} />}
      <Body />
    </>
  )
}
