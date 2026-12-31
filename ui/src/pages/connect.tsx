// Connect an app: its settings with this machine's address, the model's name and a key filled in.
// Each app's fields come from its own documentation, read on 2026-12-24. Leave out what isn't documented there.
import { useState } from 'preact/hooks'
import type { Endpoint, Endpoints, System } from '../api'
import { isAdmin, theEngine, useGet, useStore } from '../store'
import { CodeBox, Copy, CopyLine, EngineChip, Field, Tabs, Wait } from '../ui'
import { AppsPanel } from './apps'
import { NewKey } from './keys'
import { ConnectMemories } from './memories'
import { ConnectWeb } from './web'
import { ConnectDocs } from './docs'

interface Facts { at: string /* without /v1 */; key: string; model: string; name: string; context: number | null; images: boolean }
interface AppGuide { id: string; name: string; what: string; docs: string; show: (f: Facts) => preact.ComponentChildren }

const json = (v: unknown) => JSON.stringify(v, null, 2)
const Values = ({ list }: { list: [string, string][] }) => <div class="rows">{list.map(([k, v]) => <div key={k} class="c tight"><span class="mut sm">{k}</span><CopyLine text={v} /></div>)}</div>
const Do = ({ n, children }: { n: number; children: preact.ComponentChildren }) => <p class="lead"><b>{n}.</b> {children}</p>
const size = (f: Facts): [string, string][] => f.context ? [['Context window', String(f.context)]] : []

const APPS: AppGuide[] = [
  {
    id: 'openwebui', name: 'Open WebUI', what: 'A chat page for your family or team, with its own users.', docs: 'https://docs.openwebui.com/getting-started/quick-start/connect-a-provider/starting-with-openai-compatible/',
    show: (f) => <>
      <Do n={1}>In Open WebUI, open the admin settings, then Connections, and press + to add an OpenAI connection.</Do>
      <Do n={2}>Fill in these, press Verify Connection, then Save.</Do>
      <Values list={[['URL', f.at + '/v1'], ['API Key', f.key], ['Model IDs (you can leave this empty)', f.model]]} />
      {f.at.endsWith('.local') && <p class="mut sm">If Open WebUI runs in a container, it may not find names that end in .local. Choose the address with numbers above.</p>}
    </>,
  },
  {
    id: 'homeassistant', name: 'Home Assistant', what: 'Talk to your smart home with the model on this machine.', docs: 'https://www.home-assistant.io/integrations/ollama/',
    show: (f) => <>
      <Do n={1}>In Home Assistant, open <b>Settings</b>, then <b>Devices &amp; services</b>. Press <b>Add integration</b> and pick <b>Ollama</b>.</Do>
      <Do n={2}>Fill in these, then press Submit. It needs Home Assistant 2026.4 or newer.</Do>
      <Values list={[['URL', f.at], ['API key', f.key]]} />
      <Do n={3}>On the Ollama page that appears, press <b>Add conversation agent</b>. Choose the model <b>{f.model}</b>. To let it switch things on and off, tick <b>Assist</b> under <b>Control Home Assistant</b>.</Do>
      <Do n={4}>Under <b>Settings</b>, <b>Voice assistants</b>, choose the new agent as your assistant’s conversation agent.</Do>
      <p class="mut sm">Home Assistant’s context window setting does nothing here: an admin sets it in halOS.</p>
    </>,
  },
  {
    id: 'claudecode', name: 'Claude Code', what: 'A coding assistant in the terminal and in editors.', docs: 'https://code.claude.com/docs/en/llm-gateway-connect',
    show: (f) => <>
      <Do n={1}>Open the file <span class="mono">~/.claude/settings.json</span> on your computer. Create it if it isn’t there.</Do>
      <Do n={2}>Add this. If the file has an <span class="mono">env</span> part already, put the lines in there.</Do>
      <CodeBox name="~/.claude/settings.json" text={json({ env: {
        ANTHROPIC_BASE_URL: f.at, ANTHROPIC_AUTH_TOKEN: f.key, ANTHROPIC_MODEL: f.model,
        ...Object.fromEntries(['OPUS', 'SONNET', 'HAIKU', 'FABLE'].map((x) => ['ANTHROPIC_DEFAULT_' + x + '_MODEL', f.model])),
        ...(f.context && { CLAUDE_CODE_MAX_CONTEXT_TOKENS: String(f.context) }),
      } })} />
      <Do n={3}>Start <span class="mono">claude</span> again. All its work then goes to this machine, not to Anthropic. Take the lines out to go back.</Do>
      <p class="mut sm">It sends long instructions with every request, so the first answer can take a while. If it reports error 400, add <span class="mono">"CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS": "1"</span>.</p>
    </>,
  },
  {
    id: 'opencode', name: 'OpenCode', what: 'An open source coding assistant in the terminal.', docs: 'https://opencode.ai/docs/providers',
    show: (f) => <>
      <Do n={1}>Add this to <span class="mono">~/.config/opencode/opencode.json</span> on your computer.</Do>
      <CodeBox name="~/.config/opencode/opencode.json" text={json({
        $schema: 'https://opencode.ai/config.json', model: 'halos/' + f.model,
        providers: { halos: {
          name: 'halOS', env: ['HALOS_API_KEY'], package: '@opencode/ai/providers/openai-compatible', settings: { baseURL: f.at + '/v1' },
          models: { [f.model]: { name: f.name, ...(f.context && { limit: { context: f.context, output: Math.min(32000, Math.floor(f.context / 4)) } }) } },
        } },
      })} />
      <Do n={2}>Give it the key in the same terminal, then start <span class="mono">opencode</span>.</Do>
      <CopyLine text={'export HALOS_API_KEY=' + f.key} />
    </>,
  },
  {
    id: 'continue', name: 'Continue', what: 'An assistant inside VS Code and JetBrains editors.', docs: 'https://docs.continue.dev/customize/model-providers/top-level/openai',
    show: (f) => <>
      <Do n={1}>Open the list of configs above Continue’s message box and press the cog next to Local Config. That opens <span class="mono">~/.continue/config.yaml</span>.</Do>
      <Do n={2}>Put this in. If you have other models there, add only the part under <span class="mono">models</span>.</Do>
      <CodeBox name="~/.continue/config.yaml" text={`name: halOS
version: 0.0.1
schema: v1
models:
  - name: ${JSON.stringify(f.name)}
    provider: openai
    model: ${JSON.stringify(f.model)}
    apiBase: ${f.at}/v1
    apiKey: ${f.key}
    capabilities:
      - tool_use${f.images ? '\n      - image_input' : ''}${f.context ? `
    defaultCompletionOptions:
      contextLength: ${f.context}` : ''}
`} />
    </>,
  },
  {
    id: 'cline', name: 'Cline', what: 'A coding agent for VS Code and other editors.', docs: 'https://docs.cline.bot/provider-config/openai-compatible',
    show: (f) => <>
      <Do n={1}>In Cline’s settings, set API Provider to OpenAI Compatible.</Do>
      <Do n={2}>Fill in these, then press Verify.</Do>
      <Values list={[['Base URL', f.at + '/v1'], ['API Key', f.key], ['Model ID', f.model], ...size(f)]} />
      <p class="mut sm">{f.images ? 'This model reads pictures, so you can turn on Image Support.' : 'Leave Image Support off for this model.'}</p>
    </>,
  },
  {
    id: 'zed', name: 'Zed', what: 'A fast code editor with a built-in assistant.', docs: 'https://zed.dev/docs/ai/use-api-access',
    show: (f) => <>
      <Do n={1}>In Zed, run the command <span class="mono">agent: open settings</span>. Under LLM Providers, choose Add Provider, then OpenAI-compatible.</Do>
      <Do n={2}>Fill in these.</Do>
      <Values list={[['Name', 'halOS'], ['API URL', f.at + '/v1'], ['API key', f.key], ['Model', f.model], ...size(f)]} />
    </>,
  },
  {
    id: 'ollama', name: 'Ollama apps', what: 'For apps that only offer “Ollama” in their settings. halOS answers them as Ollama would.', docs: '',
    show: (f) => <>
      <Do n={1}>If the app has a field for an API key or token, fill in these.</Do>
      <Values list={[['Address (also called host or URL)', f.at], ['API key', f.key], ['Model', f.model]]} />
      <Do n={2}>If it has only an address field, such as GitHub Copilot in VS Code or JetBrains AI Assistant, use this one. The key is part of it.</Do>
      <Values list={[['Address with your key', f.at + '/ollama/' + f.key]]} />
      <p class="note sm">Treat that address like a password: whoever has it can use your key. Give each app its own key, so you can remove one without the others.</p>
      <p class="mut sm">Apps can list models and use them. They can’t download or delete any.</p>
    </>,
  },
  {
    id: 'other', name: 'Any other app', what: 'Most apps that let you set an address for OpenAI or Anthropic work.', docs: '',
    show: (f) => <>
      <p class="lead">Look for a setting called base URL, API address or endpoint, and choose “OpenAI compatible” if the app asks for a type.</p>
      <Values list={[['Address for OpenAI apps', f.at + '/v1'], ['Address for Anthropic apps', f.at], ['Key', f.key], ['Model', f.model], ...size(f)]} />
      <p class="lead">To see if a computer reaches halOS with your key, run this in its terminal. It lists the model.</p>
      <CodeBox name="In a terminal" text={`curl ${f.at}/v1/models -H "Authorization: Bearer ${f.key}"`} />
    </>,
  },
]

// What each address is for, and where an admin sets it up. halosd says which there are.
const GROUPS: [string, [string, string, string][]][] = [
  ['Chat and text', [
    ['/v1/chat/completions', 'Chat. What most apps use.', 'engines'],
    ['/v1/responses', 'Chat, in OpenAI’s newer form', 'engines'],
    ['/v1/messages', 'Chat, for Anthropic apps', 'engines'],
    ['/v1/messages/count_tokens', 'Count the tokens of a chat, for Anthropic apps', 'engines'],
    ['/v1/completions', 'Continue a piece of text', 'engines'],
    ['/v1/models', 'The list of models', 'engines'],
  ]],
  ['Search your own texts', [
    ['/v1/embeddings', 'Turn text into numbers for search', 'engines/halogen/hardware'],
    ['/v1/rerank', 'Put search results in order', 'engines/halogen/hardware'],
  ]],
  ['Apps that speak Ollama', [
    ['/api/chat', 'Chat, as Ollama takes it', 'engines'],
    ['/api/generate', 'Continue or answer one piece of text', 'engines'],
    ['/api/tags', 'The list of models', 'engines'],
    ['/api/embed', 'Turn text into numbers for search', 'engines/halogen/hardware'],
  ]],
  ['Decisions and safety', [
    ['/v1/systemone', 'Answer questions that have set options', 'engines/halogen/hardware'],
    ['/v1/moderations', 'Check text for harmful content', 'engines/halogen/hardware'],
  ]],
  ['Pictures', [
    ['/v1/images/generations', 'Make a picture', 'models/get/pictures'],
    ['/v1/images/edits', 'Change a picture', 'models/get/pictures'],
  ]],
  ['3D models', [
    ['/v1/3d/generations', 'Make a 3D model from a picture', 'chat/3d'],
  ]],
  ['Speech and sound', [
    ['/v1/audio/speech', 'Read text aloud, make music and sounds', 'chat/speech'],
    ['/v1/audio/transcriptions', 'Write down what is said', 'chat/speech'],
  ]],
  ['Memories', [
    ['/v1/memories', 'What your apps remember. Needs a key that may use memories.', ''],
    ['/v1/mcp', 'The same, also web search and library docs, for apps that speak MCP', ''],
  ]],
  ['Web search', [
    ['/v1/web/search', 'Search the web. Needs a key that may use the web.', 'settings/web'],
    ['/v1/web/read', 'Read a page as plain text', 'settings/web'],
  ]],
  ['Monitoring', [['/metrics', 'Numbers for Prometheus. Needs a key for metrics.', '']]],
]
const STATES: Record<Endpoint['state'], [string, string]> = { ready: ['ok', 'Ready'], asleep: ['wa', 'Wakes when called'], starting: ['wa', 'Starting'], off: ['', 'Not available'] }

function Addresses({ admin }: { admin: boolean }) {
  const { data, error, reload } = useGet<Endpoints>('/endpoints', '', 5000)
  if (!data) return <Wait error={error} retry={reload} />
  const at = location.origin
  return <>
    <p class="mut lead">Every address an app can call on this machine, and what answers it right now. All of them take an API key.</p>
    {data.works_for && <p class="note">This machine works for {data.works_for}. Point your apps there.</p>}
    <section class="pn c"><span class="mut sm">Put this in front of each one</span><CopyLine text={at} /></section>
    {GROUPS.map(([name, list]) => {
      const here = list.flatMap(([path, what, setup]) => { const row = data.rows.find((r) => r.path === path); return row ? [{ ...row, what, setup }] : [] })
      return here.length > 0 && <section key={name} class="pn c">
        <h2>{name}</h2>
        <div class="rows">{here.map((r) => <div key={r.path} class="ep">
          <div class="ep-a"><code>{r.path}</code><Copy text={at + r.path} /></div>
          <div class="ep-w"><span>{r.what}</span><span class="mut sm">{r.by}</span></div>
          <div class="ep-s"><span class={'ch ' + STATES[r.state][0]}>{STATES[r.state][1]}</span>
            {r.state === 'off' && !data.works_for && (admin ? <a class="sm" href={'#/' + r.setup}>Set up</a> : <span class="mut sm">Ask an admin</span>)}</div>
        </div>)}</div>
      </section>
    })}
  </>
}

export function Connect({ sub }: { sub: string[] }) {
  const { overview } = useStore()
  const admin = isAdmin()
  const { data } = useGet<System>(admin ? '/system' : null)
  const [at, setAt] = useState(location.origin)
  const [key, setKey] = useState('')
  const [made, setMade] = useState('')
  const [making, setMaking] = useState(false)
  const app = APPS.find((a) => a.id === sub[0]) ?? APPS[0]
  const e = theEngine(overview)
  const places = [...new Set([location.origin, ...(data?.addresses ?? [])])]
  const facts: Facts = {
    at, key: key.trim() || 'YOUR_KEY', model: e?.model_name || 'MODEL_NAME', name: e?.model?.name ?? 'halOS', context: e?.context ?? null, images: !!e?.images,
  }
  const all = sub[0] === 'endpoints'
  const own = sub[0] === 'halos'
  const tabs = <Tabs base="/connect" now={sub[0] === 'docs' ? 'docs' : sub[0] === 'web' ? 'web' : sub[0] === 'memories' ? 'memories' : own ? 'halos' : all ? 'endpoints' : 'openwebui'} label="Connect" items={[['openwebui', 'Set up an app'], ['halos', 'halOS app'], ['endpoints', 'All addresses'], ['memories', 'Memories'], ['web', 'Web search'], ['docs', 'Library docs']]} />
  if (own) return <>{tabs}<AppsPanel /></>
  if (sub[0] === 'memories') return <>{tabs}<ConnectMemories app={sub[1]} /></>
  if (sub[0] === 'web') return <>{tabs}<ConnectWeb app={sub[1]} /></>
  if (sub[0] === 'docs') return <>{tabs}<ConnectDocs app={sub[1]} /></>
  if (all) return <>{tabs}<Addresses admin={admin} /></>
  return (
    <>
      {tabs}
      <p class="mut lead">Use the model on this machine in the apps you already have. Fill in this part once, then copy the settings for your app.</p>
      <section class="pn c">
        <div class="g2">
          <div class="c">
            <label class="f">Address of this machine
              <select class="in" value={at} onChange={(x) => setAt(x.currentTarget.value)}>{places.map((p) => <option key={p} value={p}>{p}</option>)}</select>
              <span class="mut sm">{places.length > 1 ? 'The first one is how you opened this page. Choose one that the app’s computer can reach.' : 'This is how you opened this page. The app’s computer has to reach it too.'}</span>
            </label>
            <div class="r"><span class="mut">Model</span><b>{e?.model?.name ?? 'None yet'}</b>{e && <EngineChip e={e} />}</div>
            {!e?.model_name && <p class="mut sm">{e?.model ? 'Its name for apps shows here once it runs.' : 'Choose and start a model first. Its name for apps then shows here.'} Until then the settings below say MODEL_NAME.</p>}
          </div>
          <div class="c">
            <Field label="Key" value={key} set={(v) => { setKey(v); setMade('') }} placeholder="hal_…" required={false} help={made ? 'Made now. halOS shows it only until you leave this page, so copy your settings first.' : 'Paste one you have, or make one. It stays in this page and fills in the settings below.'} />
            <div class="r"><button type="button" class="b p" onClick={() => setMaking(true)}>Make a key</button><a class="b" href={admin ? '#/credentials/keys' : '#/access'}>See your keys</a></div>
          </div>
        </div>
      </section>
      <Tabs base="/connect" now={app.id} label="Apps" items={APPS.map((a) => [a.id, a.name])} />
      <section class="pn c guide">
        <div><h2>{app.name}</h2><p class="mut">{app.what}</p></div>
        {!key.trim() && <p class="note sm">Make or paste a key above, and it replaces YOUR_KEY here.</p>}
        {app.show(facts)}
        {app.docs && <p class="mut sm">From <a href={app.docs} target="_blank" rel="noreferrer">{app.name}’s own guide</a>, as of December 2026. halOS doesn’t come with these apps.</p>}
      </section>
      {making && <NewKey kind="user" name={app.id === 'other' ? '' : app.name} close={() => setMaking(false)} made={() => {}} got={(s) => { setKey(s); setMade(s) }} />}
    </>
  )
}
