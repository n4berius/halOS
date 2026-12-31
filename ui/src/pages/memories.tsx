// Memories: short notes a person's apps keep and share. The page where they read and change their
// own, the steps to connect an app, and for admins the room there is.
import { useState } from 'preact/hooks'
import { del, get, post, put, type Memories as Kept, type Memory, type MemoryRoom } from '../api'
import { ago, bytes } from '../format'

// A few short notes aren't nothing.
const room = (n: number) => (n > 0 && n < 1000 ? 'less than 1 KB' : bytes(n))
import { ask, say, useGet } from '../store'
import { Empty, CodeBox, Bar, Chip, CopyLine, Dialog, Field, Form, Tabs, Wait } from '../ui'
import { NewKey } from './keys'

function Edit({ memory, close, saved }: { memory: Memory | null; close: () => void; saved: () => void }) {
  const [title, setTitle] = useState(memory?.title ?? '')
  const [project, setProject] = useState(memory?.project ?? '')
  const [text, setText] = useState(memory?.text ?? '')
  return (
    <Dialog title={memory ? 'Change a memory' : 'Add a memory'} close={close}>
      <Form ok="Save" busy="Saving" onCancel={close} run={async () => {
        const body = { title, project, text }
        if (memory) await put('/memories/' + memory.id, body)
        else await post('/memories', body)
        saved()
        close()
      }}>
        <Field label="Title" value={title} set={setTitle} placeholder="How I like answers" focus />
        <Field label="Project (optional)" value={project} set={setProject} required={false} />
        <label class="f">Text<textarea class="in" rows={8} value={text} onInput={(e) => setText(e.currentTarget.value)} /></label>
      </Form>
    </Dialog>
  )
}

export function Memories() {
  const [q, setQ] = useState('')
  const [project, setProject] = useState('')
  const [pages, setPages] = useState<Memory[]>([])
  const [edit, setEdit] = useState<Memory | 'new' | null>(null)
  const filter = 'q=' + encodeURIComponent(q) + (project ? '&project=' + encodeURIComponent(project) : '')
  const { data, error, reload } = useGet<Kept>('/memories?' + filter, '', 10000)
  if (!data) return <Wait error={error} retry={reload} />
  // What "Show more" added is read again after every change.
  const fresh = () => { setPages([]); reload() }
  const items = [...data.items, ...pages.filter((p) => !data.items.some((m) => m.id === p.id))]
  const more = async () => {
    const next = await get<Kept>('/memories?' + filter + '&offset=' + items.length)
    setPages([...pages, ...next.items])
  }
  const remove = (m: Memory) => ask({ title: 'Delete this memory?', text: m.title, ok: 'Delete', danger: true, run: async () => { await del('/memories/' + m.id); fresh() } })
  const removeAll = () => ask({ title: 'Delete all your memories?', text: 'They can’t be brought back.', ok: 'Delete all', danger: true, run: async () => { await del('/memories'); fresh(); say('Deleted') } })
  return (
    <>
      <p class="mut lead">What your apps remember for you. An app with one of your API keys can read and add to this, if you let the key. Others can’t open your memories, admins included.</p>
      <section class="pn c">
        <div class="r"><span class="grow"><b>{room(data.used)}</b> <span class="mut">of {bytes(data.most)} used, {data.count === 1 ? '1 memory' : data.count + ' memories'}</span></span><a class="b p" href="#/connect/memories">Connect an app</a></div>
        <Bar part={data.most ? Math.min(data.used / data.most, 1) : 1} label="Room used" />
        <div class="r">
          <input class="in" style={{ flex: '1 1 220px', width: 'auto' }} type="search" placeholder="Search memories" aria-label="Search memories" value={q} onInput={(e) => { setQ(e.currentTarget.value); setPages([]) }} />
          {(data.projects.length > 0 || project) && <select class="in" style={{ width: 'auto', maxWidth: '100%' }} aria-label="Project" value={project} onChange={(e) => { setProject(e.currentTarget.value); setPages([]) }}>
            <option value="">All projects</option>{data.projects.map((p) => <option key={p} value={p}>{p}</option>)}
          </select>}
          <button type="button" class="b" onClick={() => setEdit('new')}>Add one</button>
        </div>
      </section>
      {!items.length && (q || project ? <p class="mut">Nothing matches.</p> : <Empty title="Nothing is remembered yet" icon="M6 4h12v17l-6-4-6 4z"><p class="mut">Connect an app, or add one yourself.</p></Empty>)}
      {items.map((m) => <section key={m.id} class="pn c">
        <div class="r"><h2 class="grow" style={{ overflowWrap: 'anywhere', minWidth: 0 }}>{m.title}</h2>{m.project && <Chip kind="in2">{m.project}</Chip>}</div>
        <p style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{m.text.length > 600 ? m.text.slice(0, 600) + '…' : m.text}</p>
        <div class="r"><span class="mut sm grow">{m.by ? 'Saved by ' + m.by : 'Written by you'}, {ago(m.updated)}</span><div class="r nw"><button type="button" class="b" aria-label={'Change ' + m.title} onClick={() => setEdit(m)}>Edit</button><button type="button" class="b d" aria-label={'Delete ' + m.title} onClick={() => remove(m)}>Delete</button></div></div>
      </section>)}
      {items.length < data.total && <div class="r"><button type="button" class="b" onClick={() => more().catch(() => say('halOS didn’t answer. Try again.', true))}>Show more</button></div>}
      {data.count > 0 && <div class="r"><a class="b" href="/api/memories/download" download>Download all</a><button type="button" class="b d" onClick={removeAll}>Delete all</button></div>}
      {edit && <Edit memory={edit === 'new' ? null : edit} close={() => setEdit(null)} saved={fresh} />}
    </>
  )
}

export const APPS: [string, string, (at: string, key: string) => string, string][] = [
  ['claudecode', 'Claude Code', (at, key) => `claude mcp add --transport http --scope user halos-memory \\\n  ${at}/v1/mcp \\\n  --header "Authorization: Bearer ${key}"`, 'Run this in a terminal on the computer with Claude Code.'],
  ['codex', 'Codex', (at) => `[mcp_servers.halos-memory]\nurl = "${at}/v1/mcp"\nbearer_token_env_var = "HALOS_API_KEY"`, 'Add this to ~/.codex/config.toml, and set HALOS_API_KEY to your key where you start Codex.'],
  ['opencode', 'OpenCode', (at, key) => JSON.stringify({ mcp: { servers: { 'halos-memory': { type: 'remote', url: at + '/v1/mcp', oauth: false, headers: { Authorization: 'Bearer ' + key } } } } }, null, 2), 'Add this to ~/.config/opencode/opencode.json.'],
  ['cline', 'Cline', (at, key) => JSON.stringify({ mcpServers: { 'halos-memory': { type: 'streamableHttp', url: at + '/v1/mcp', headers: { Authorization: 'Bearer ' + key } } } }, null, 2), 'Add this to Cline’s MCP settings file, cline_mcp_settings.json.'],
  ['zed', 'Zed', (at, key) => JSON.stringify({ context_servers: { 'halos-memory': { url: at + '/v1/mcp', headers: { Authorization: 'Bearer ' + key } } } }, null, 2), 'Add this to Zed’s settings.json.'],
  ['other', 'Any other app', (at, key) => `Address: ${at}/v1/mcp\nHeader:  Authorization: Bearer ${key}`, 'Look for a setting to add an MCP server by its address (Streamable HTTP), with a header of your own.'],
]
/** Where each app's text goes, as the name over it. */
export const FILES: Record<string, string> = {
  claudecode: 'In a terminal', codex: '~/.codex/config.toml', opencode: '~/.config/opencode/opencode.json',
  cline: 'cline_mcp_settings.json', zed: 'settings.json', other: 'The address and header',
}
const HINT = 'At the start of a task, search halos-memory. Save what is worth knowing next time.'

export function ConnectMemories({ app }: { app: string }) {
  const [making, setMaking] = useState(false)
  const [made, setMade] = useState('')
  const at = location.origin
  const [id, name, code, where] = APPS.find((a) => a[0] === app) ?? APPS[0]
  const text = code(at, made || 'YOUR_KEY')
  return (
    <>
      <p class="mut lead">Let the apps you already use share one memory, so what one learns the others know. Works with any model, also one that isn’t on this machine.</p>
      <section class="pn c">
        <h2>1. Make a key that may use your memories</h2>
        <p class="mut">One key for each app. You see which app saved what.</p>
        <div class="r"><button type="button" class="b p" onClick={() => setMaking(true)}>Make a key</button><a class="b" href="#/chat/memories">See your memories</a></div>
        {made && <p class="note sm">Made now, and filled in below. halOS shows it only until you leave this page.</p>}
      </section>
      <Tabs base="/connect/memories" now={id} label="Apps" items={APPS.map((a) => [a[0], a[1]] as [string, string])} />
      <section class="pn c guide">
        <h2>2. Add it to {name}</h2>
        <p class="mut">{where}</p>
        <CodeBox name={FILES[id] ?? 'Add this'} text={text} />
        <h2>3. Tell it to use them</h2>
        <p class="mut">Apps don’t always look by themselves. Put this line in the app’s instructions file, such as AGENTS.md or CLAUDE.md.</p>
        <CopyLine text={HINT} />
      </section>
      <section class="pn c"><h2>Without MCP</h2><p class="mut">Any program can read, write and search over plain web addresses with the same key.</p><CopyLine text={at + '/v1/memories'} /></section>
      {making && <NewKey kind="user" memory="write" close={() => setMaking(false)} made={() => {}} got={setMade} />}
    </>
  )
}

function Amounts({ data, saved }: { data: MemoryRoom; saved: () => void }) {
  const [each, setEach] = useState(String(data.each_mb))
  const [all, setAll] = useState(String(data.all_mb))
  return (
    <Form ok="Save" busy="Saving" run={async () => { await put('/memory-room', { each_mb: Number(each), all_mb: Number(all) }); saved(); say('Saved') }}>
      <div class="g2">
        <label class="f">Each person, in MB<input class="in" type="number" min={0} max={100000} step={1} required value={each} onInput={(e) => setEach(e.currentTarget.value)} /><span class="mut sm">One person can get more or less under Users.</span></label>
        <label class="f">Everyone together, in MB<input class="in" type="number" min={0} max={100000} step={1} required value={all} onInput={(e) => setAll(e.currentTarget.value)} /><span class="mut sm">{data.free === null ? '' : 'On the drive: ' + bytes(data.free) + ' free.'}</span></label>
      </div>
    </Form>
  )
}

export function Room() {
  const { data, error, reload } = useGet<MemoryRoom>('/memory-room')
  if (!data) return <Wait error={error} retry={reload} />
  return (
    <section class="pn c">
      <h2>Room for memories</h2>
      <p class="mut">What apps remember for people. When it is full, they are told so and can’t save more. Nothing is deleted by itself.</p>
      <Amounts data={data} saved={reload} />
      <div class="rows">{data.people.map((p) => <div key={p.name} class="c tight">
        <div class="r"><b class="grow">{p.name}</b><span class="mut sm">{room(p.used)} of {bytes(p.most)}{p.own ? ' (own limit)' : ''}</span></div>
        <Bar part={p.most ? Math.min(p.used / p.most, 1) : 1} label={p.name} />
      </div>)}</div>
      <p class="mut sm">You see how much room each person takes, not what is in it.</p>
    </section>
  )
}
