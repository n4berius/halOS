// An in-memory stand-in for halosd, for working on the UI without a machine: `npm run dev:mock`.
// POST /__mock {"tour": "due"} shows the tour. {"scene": "first" | "empty" | "ready" | "user" | "failed" | "loom" | "sparse" | "asleep"} jumps to a state. Any password works except "wrong".
import type { IncomingMessage, ServerResponse } from 'node:http'
import type { Plugin } from 'vite'
import type { Costs, CostModel, CostSettings, Limit, Plans, UsedLimit, CatalogModel, Config, ShareModel, EngineState, Estimate, InstalledModel, Job, Key, History, Metrics, Setting, UsageRow, User } from '../src/api'

const GB = 1e9
const now = () => Math.floor(Date.now() / 1000)
const set = (key: string, group: string, label: string, help: string, kind: Setting['kind'], def: string, more: Partial<Setting> = {}): Setting => ({ key, group, label, help, kind, default: def, choices: [], advanced: false, only: null, ...more })
const ch = (...a: [string, string][]) => a.map(([value, label]) => ({ value, label }))
const CM = 'Conversations and memory'
const SETTINGS: Setting[] = [
  set('HALOGEN_MODEL_ID', 'Model', 'Name apps see', 'What the model is called in the API. Leave empty for its own name.', 'text', '', { advanced: true }),
  set('HALOGEN_CTX', CM, 'Longest conversation', 'The most text one conversation can hold.', 'choice', '262144', { choices: ch(['65536', '65,536 tokens'], ['131072', '131,072 tokens'], ['262144', '262,144 tokens'], ['1048576', '1M tokens']), only: 'native' }),
  set('HALOGEN_KV_POOL_POSITIONS', CM, 'Memory for conversations', 'How much text stays ready across everyone. This is the setting that uses the most memory.', 'choice', '524288', { choices: ch(['131072', '131,072 tokens'], ['262144', '262,144 tokens'], ['524288', '524,288 tokens'], ['786432', '786,432 tokens'], ['1048576', '1,048,576 tokens']), only: 'native' }),
  set('HALOGEN_KV_SLOTS', CM, 'Replies at the same time', 'More people get an answer at once, each a little slower.', 'choice', '4', { choices: ch(['1', '1'], ['2', '2'], ['4', '4'], ['8', '8']), only: 'native' }),
  set('HALOGEN_KV8', CM, 'Compact conversation memory', 'Nearly halves the memory conversations take. Answers can differ slightly.', 'toggle', '0', { only: 'native' }),
  set('HALOGEN_HOST_RESERVE_GIB', CM, 'Memory kept for the system (GiB)', 'Too little makes long prompts slow.', 'number', '20', { advanced: true, min: 4, max: 64 }),
  set('HALOGEN_PROMPT_CACHE', 'Speed', 'Remember conversations', 'Lets a follow-up start in about 2 seconds, not re-read everything.', 'choice', '2', { choices: ch(['2', 'On (recommended)'], ['1', 'On, repeats stay identical'], ['0', 'Off']) }),
  set('HALOGEN_DRAFTER_DEFAULT', 'Speed', 'Draft ahead', 'Guesses the next words and checks them. Faster, with the same answers.', 'toggle', '', { advanced: true }),
  set('HALOGEN_ENABLE_THINKING', 'Replies', 'Think before answering', 'Used when an app does not say.', 'toggle', '1'),
  set('HALOGEN_TEMPERATURE', 'Replies', 'Temperature', '0 gives the same answer each time. Empty uses the model default.', 'number', '', { advanced: true, min: 0, max: 2 }),
  set('HALOGEN_LOOM_PRESET', 'Loom', 'Preset', 'A package can carry several ready setups.', 'text', '', { only: 'loom' }),
  set('HALOGEN_LOOM_SAMPLER', 'Loom', "Halogen's reply controls", 'Adds structured output and penalties to packages that allow it.', 'toggle', '1', { only: 'loom' }),
]
const NPU = [['qwen3-embedding-0.6b', 'Qwen3-Embedding-0.6B', 0.8, 'embed'], ['qwen3-asr-0.6b', 'qwen3-asr-0.6b', 1.6, 'transcribe'], ['qwen3-tts-0.6b-customvoice', 'qwen3-tts-0.6b-customvoice', 4, 'speak']] as const
interface Base { id: string; name: string; text: string; repo: string; gib: number; download: number; speed: string; tags: string[]; format: 'native' | 'loom' }
const CATALOG: Base[] = [
  { id: 'qwen38-flash-next', name: 'Qwen3.8-Flash-Next', text: "Halogen's main model, and the strongest choice for coding agents and long conversations.", repo: 'peonist-ai/halogen-qwen3.8-flash-next', gib: 62.1, download: 113 * GB, speed: '100 tokens a second', tags: [], format: 'native' },
  { id: 'qwen4-35b-ht4', name: 'Qwen4-35B-A3B (4-bit)', text: 'Fast and light. Serves many people or agents at once, and can read images.', repo: 'peonist-ai/halogen-qwen4-35b-a3b-ht4', gib: 17, download: 37.5 * GB, speed: '161 tokens a second', tags: ['Reads images'], format: 'native' },
  { id: 'qwen38-27b', name: 'Qwen3.8-27B', text: 'The smallest download. Can read images.', repo: 'peonist-ai/halogen-qwen3.8-27b-ht4', gib: 12.8, download: 13.7 * GB, speed: '38 tokens a second', tags: ['Reads images'], format: 'native' },
  { id: 'loom-gpt-oss-20b', name: 'gpt-oss 20B', text: 'A ready-made Loom package. A good all-round helper.', repo: 'peonist-ai/loom-gpt-oss-20b', gib: 14, download: 13.2 * GB, speed: '', tags: [], format: 'loom' },
]

const world = () => ({
  scene: 'first', sleep: 0, password: false, user: null as null | { name: string; role: 'admin' | 'user' },
  engine: { state: 'not_set_up' as EngineState, message: '', version: '0.24.1', since: null as number | null, at: 0 },
  config: { model: null, values: {}, extra: {}, mode: 'gpu', npu_models: [] } as Config,
  jobs: [] as Job[], installed: [] as InstalledModel[], hf: false, dismissed: [] as string[], image: false, tokens: 0, busy: false, logsCleared: false,
  invites: [{ id: 'a', label: 'Grandma with a rather long name to fit a phone', preset: 'Standard' as string | null, by: 'halos_admin', created: now(), expires: now() + 2 * 86400 }],
  users: [{ name: 'halos_admin', role: 'admin', main: true, tokens_month: 2.6e6, created: now(), last_login: now() - 60, limit: null }] as User[],
  keys: [] as Key[],
  chats: [] as any[],
  tour: 'done' as 'due' | 'offer' | 'done',
  asks: [] as string[],
  costs: { currency: 'USD', per_dollar: 1, per_kwh: 0.14, extra_watts: 0, paid: null, prices: {} } as CostSettings,
  plans: { priority: true, unit: 'tokens', day: 0, zone: null, presets: ([['Standard', 5, 1, 1, 0.25], ['Pro', 20, 4, 5, 1], ['Ultra', 50, 10, 12, 3], ['Max', 100, 20, 25, 5]] as const).map(([name, a, b, c, d]) => ({ name, tokens: { week: a * 1e6, five_hours: b * 1e6 }, credits: { week: c * 1e6, five_hours: d * 1e6 } })) } as Plans,
})
let w = world()

const family = (s: string) => ['Qwen3.8-Flash-Next', 'Qwen4-35B-A3B', 'Qwen3.8-27B', 'NemoChonk', 'Flint'].find((f) => s.toLowerCase().includes(f.toLowerCase())) ?? ''
const main = (c: Base): InstalledModel => ({ id: c.id, name: c.name, source: 'huggingface', update: null, updating: false, previous: null, repo: c.repo, size: c.download, engine: 'halogen', in_use: false, kind: 'main', family: family(c.repo + c.name), format: c.format, tags: c.tags, refusals_removed: false, accepted: null, makes: null })
const filled = (l: Partial<Limit>): Limit => {
  const p = w.plans.presets.find((p) => p.name === l.preset)
  return p ? { unit: w.plans.unit, most: p[w.plans.unit].week, every: 'week', five_hours: p[w.plans.unit].five_hours, preset: p.name } : { unit: 'tokens', most: 0, every: 'week', five_hours: null, preset: null, ...l }
}
const RESETS = { day: 5 * 3600, week: 3.2 * 86400, month: 8 * 86400, total: 0 }
const used = (some: Partial<Limit> | null | undefined, n: number, five = 0): UsedLimit | null => {
  if (!some) return null
  const l = filled(some)
  return { ...l, used: n, resets: l.every === 'total' ? null : now() + RESETS[l.every], asked: null, five: l.five_hours ? { used: five, resets: five ? now() + 2.4 * 3600 : null } : null }
}
function scene(name: string) {
  w = world()
  w.scene = name
  w.sleep = name === 'asleep' ? 30 : 0
  if (name === 'first') return
  w.password = true
  w.user = { name: 'halos_admin', role: 'admin' }
  if (name === 'empty') return
  w.installed = [main(CATALOG[0]), main(CATALOG[1]), { ...main(CATALOG[3]) }, { ...main(CATALOG[0]), id: 'added-calibrated', name: 'Qwen3.8-Flash-Next-HGN', repo: 'johnlockejrr/Qwen3.8-Flash-Next-HGN' }, { id: 'npu-embed', name: 'Qwen3 Embedding 0.6B', source: 'huggingface', update: null, updating: false, previous: null, repo: 'peonist-ai/npu-embed', size: 0.7 * GB, engine: 'halogen', in_use: true, kind: 'npu', family: '', format: 'native', tags: [], refusals_removed: false, accepted: null, makes: null }, { id: 'local-old', name: 'my-old-model.gguf', source: 'local', update: null, updating: false, previous: null, repo: '', size: 8.1 * GB, engine: null, in_use: false, kind: 'main', family: '', format: 'native', tags: [], refusals_removed: false, accepted: null, makes: null }]
  w.image = true
  const m = name === 'loom' ? CATALOG[3] : CATALOG[0]
  w.config = { model: m.id, values: { HALOGEN_KV_SLOTS: '2' }, extra: { HALOGEN_KEEPALIVE_TIMEOUT: '300' }, mode: 'both', npu_models: ['npu-embed'] }
  if (name === 'full') {
    const one = (name: string, repo: string, gb: number, more: Partial<InstalledModel> = {}): InstalledModel => ({ id: repo + name, name, source: 'huggingface', update: null, updating: false, previous: null, repo, size: gb * GB, engine: 'halogen', in_use: false, kind: 'main', family: family(name + repo), format: 'native', tags: [], refusals_removed: false, accepted: null, makes: null, ...more })
    const npu = (name: string, gb: number, in_use: boolean) => one(name, 'peonist-ai/' + name, gb, { kind: 'npu', family: '', in_use })
    w.installed = [
      one('Qwen3.8-Flash-Next', 'peonist-ai/halogen-qwen3.8-flash-next', 113, { id: w.config.model ?? CATALOG[0].id, tags: ['Reads images'], context: 1048576 }),
      one('Qwen3.8-Flash-Next-HGN', 'johnlockejrr/Qwen3.8-Flash-Next-HGN', 113),
      one('Qwen3.8-Flash-Next-heretic', 'Quat3rnion/Qwen3.8-Flash-Next-heretic', 108, { refusals_removed: true, accepted: { by: 'halos_admin', at: now() - 86400 } }),
      one('Qwen4-35B-A3B (4-bit)', 'peonist-ai/halogen-qwen4-35b-a3b-ht4', 37.5, { update: { download: 2 * GB, changes: '' }, tags: ['Reads images'], context: 1048576 }),
      one('Qwen4-35B-A3B (5-bit)', 'peonist-ai/halogen-qwen4-35b-a3b-ht5', 42.2),
      one('Qwen4-35B-A3B GGUF (Q4_K_M)', 'unsloth/Qwen4-35B-A3B-GGUF', 22.1, { engine: 'llama', previous: 21.8 * GB }),
      one('NemoChonk', 'johnlockejrr/NemoChonk-Loom', 71, { format: 'loom' }),
      one('gpt-oss 20B', 'ggml-org/gpt-oss-20b-GGUF', 12.1, { engine: 'llama' }),
      one('Gemma 4 E4B', 'ggml-org/gemma-4-E4B-it-GGUF', 5.4, { engine: 'llama', tags: ['Reads images'] }),
      one('ACE Music v1 Flash', 'wenis/ace-music-v1-flash', 9.8, { format: 'loom', makes: 'Music' }),
      one('MOSS SoundEffect', 'wenis/moss-soundeffect', 6.3, { format: 'loom', makes: 'Sound effects' }),
      npu('Qwen3-Embedding-0.6B', 0.7, true), npu('Qwen3-Reranker-0.6B', 0.7, true), npu('Qwen3Guard-Gen-0.6B', 0.8, false), npu('Qwen3-ASR-0.6B', 0.9, true),
      one('my-old-model.gguf', '', 8.1, { source: 'local', engine: null, family: '' }),
    ]
    w.config.npu_models = w.installed.filter((m) => m.in_use).map((m) => m.id)
    for (const m of w.installed) if (m.makes) m.fixed = true
  }
  w.engine = { ...w.engine, state: 'running', since: now() - 11000 }
  w.jobs = [
    ...(name === 'full' ? [{ id: 's1', kind: 'model', title: 'NemoChonk', state: 'running', done: 44 * GB, total: 71 * GB, rate: 280e6, message: '', model: null, copy: true, share: 'a1', sends: 'johnlockejrr/NemoChonk-LoomNemoChonk', updated: now() } as unknown as Job] : []),
    { id: 'j1', kind: 'model', title: 'Qwen3.8-27B', state: 'running', done: 4.1 * GB, total: 13.7 * GB, rate: 62e6, message: '', model: 'qwen38-27b', updated: now() },
    { id: 'j2', kind: 'model', title: 'Read text aloud', state: 'paused', done: 1.2 * GB, total: 3.1 * GB, rate: 0, message: '', model: 'npu-tts', updated: now() },
    { id: 'j3', kind: 'model', title: 'Qwen4-35B-A3B (4-bit)', state: 'done', done: 37.5 * GB, total: 37.5 * GB, rate: 0, message: '', model: 'qwen4-35b-ht4', updated: now() - 9000 },
    { id: 'j4', kind: 'model', title: 'Turn speech into text', state: 'failed', done: 0.4 * GB, total: 1.4 * GB, rate: 0, message: 'The connection to Hugging Face was lost.', model: 'npu-asr', updated: now() - 9999 },
    { id: 'j5', kind: 'image', title: 'Halogen 0.24.1', state: 'done', done: 6 * GB, total: 6 * GB, rate: 0, message: '', updated: now() - 90000 },
  ]
  w.users.push({ name: 'maria', role: 'admin', main: false, tokens_month: 9.8e6, created: now(), last_login: now() - 7200, limit: null, memory_mb: null, passkeys: 1, totp: false }, { name: 'sam', role: 'user', main: false, tokens_month: 410000, created: now(), last_login: now() - 3 * 86400, limit: null, memory_mb: null, passkeys: 0, totp: true })
  Object.assign(w.users.find((u) => u.name === 'sam')!, { limit: used({ preset: 'Standard' }, 2.1e6, 870000) })
  const key = (id: string, n: string, owner: string, kind: Key['kind'], scope: Key['scope'], last: number | null): Key => ({ id, name: n, kind, owner, scope, hint: 'hal_' + id + '…9f', created: now(), last_used: last, expires: id === '7Qd2' ? now() + 4 * 86400 : null, tokens_month: last ? 1234567 : 0, cost_month: last ? 41000 : 0, limit: null, limit_by_admin: false, memory: 'none' })
  w.keys = [key('7Qd2', 'Coding agent', 'maria', 'user', 'models', now() - 120), key('bM4x', 'Laptop', 'sam', 'user', 'models', now() - 4000), key('4vRm', 'LiteLLM proxy', 'halos_admin', 'service', 'models', now() - 10), key('Kc8a', 'Prometheus', 'halos_admin', 'service', 'metrics', null)]
  if (name === 'asleep') Object.assign(w.engine, { state: 'asleep', since: now() - 5400 })
  if (name !== 'user') { w.asks = ['user:sam']; w.users.find((u) => u.name === 'sam')!.limit!.asked = 'waiting' }
  w.keys[0].limit = used({ most: 2e6, five_hours: 5e5 }, 1432000, 5e5)
  w.keys[2].limit = used({ preset: 'Max' }, 1e8, 3e6)
  if (name === 'user') w.user = { name: 'sam', role: 'user' }
  if (name === 'failed') Object.assign(w.engine, { state: 'failed', since: null, message: 'The model needs more memory than this machine has free. Lower "Memory for conversations" and try again.' })
}

function estimate(c: Config): Estimate {
  const m = CATALOG.find((x) => x.id === c.model)
  const total = 125
  if (!m) return { total_gib: total, segments: [], used_gib: 0, verdict: 'fits', text: '', fix: null }
  const loom = m.format === 'loom'
  const pool = loom ? 0 : (14.4 * Number(c.values.HALOGEN_KV_POOL_POSITIONS ?? 524288)) / 524288 * (c.values.HALOGEN_KV8 === '1' ? 0.57 : 1) * 1.6
  const npu = c.mode === 'both' ? NPU.filter((n) => c.npu_models.includes(n[0])).reduce((a, n) => a + n[2], 0) : 0
  const reserve = Number(c.values.HALOGEN_HOST_RESERVE_GIB ?? 12)
  const used = m.gib + pool + (loom ? 0 : 12.4) + npu + reserve
  const free = Math.max(0, total - used)
  const verdict = used > total ? 'too_big' : free < 4 ? 'tight' : 'fits'
  return {
    total_gib: total, used_gib: used, verdict,
    segments: [['Model', m.gib], ['Conversations', pool], ['Working memory', loom ? 0 : 12.4], ['NPU models', npu], ['halOS', 0.067], ['System reserve', reserve - 0.067], ['Free', free]].map(([name, gib]) => ({ name: name as string, gib: gib as number })),
    text: verdict === 'fits' ? 'This leaves enough room for the system.' : 'This would not leave enough room for the system. halOS can lower the memory for conversations until it fits.',
    fix: verdict === 'fits' ? null : { HALOGEN_KV_POOL_POSITIONS: '262144' },
  }
}

// Moves downloads and the engine on, four times a second.
function step() {
  for (const j of w.jobs) if (j.state === 'running') {
    j.rate = 60e6 + Math.random() * 9e6
    j.done = Math.min(j.total, j.done + (w.scene === 'ready' || w.scene === 'user' ? j.rate / 4 : j.total / 24))
    j.updated = now()
    if (j.done < j.total) continue
    j.state = 'done'
    j.rate = 0
    if (j.kind === 'image') { w.image = true; start() }
    else if (!w.installed.some((m) => m.id === j.model)) {
      const c = CATALOG.find((x) => x.id === j.model), n = NPU.find((x) => x[0] === j.model)
      w.installed.push(c ? main(c) : { id: j.model!, name: n?.[1] ?? j.title, source: 'huggingface', update: null, updating: false, previous: null, repo: n ? 'peonist-ai/' + n[0] : j.title, size: j.total, engine: 'halogen', in_use: false, kind: n ? 'npu' : 'main', family: '', format: 'native', tags: [], refusals_removed: false, accepted: null, makes: null })
    }
  }
  if (w.engine.state === 'starting' && Date.now() - w.engine.at > 5000) Object.assign(w.engine, { state: 'running', message: '', since: now() })
}
function start() {
  if (!w.image) {
    w.engine.state = 'installing'
    w.jobs.unshift({ id: 'i' + Date.now(), kind: 'image', title: 'Halogen ' + w.engine.version, state: 'running', done: 0, total: 6 * GB, rate: 0, message: '', updated: now() })
  } else Object.assign(w.engine, { state: 'starting', message: 'Reading the model from the drive.', at: Date.now(), since: null })
}
function fetchModel(b: { catalog?: string; repo?: string; files?: string[] }) {
  const c = CATALOG.find((x) => x.id === b.catalog), n = NPU.find((x) => x[0] === b.catalog)
  const id = 'd' + Date.now()
  w.jobs = [{ id, kind: 'model', title: c?.name ?? n?.[1] ?? b.repo!, state: 'running', done: 0, total: c?.download ?? 1.4 * GB, rate: 0, message: '', model: b.catalog ?? b.repo!.replace('/', '--'), updated: now() }, ...w.jobs]
  return { job: id }
}
const summary = () => {
  const m = w.installed.find((x) => x.id === w.config.model)
  return { id: 'halogen', name: 'Halogen', experimental: false, issues_url: 'https://github.com/peonist-ai/halogen-flash-server/issues', audio: true, description: 'Built for Strix Halo. Runs large models fast on the GPU and small helpers on the NPU.', ...w.engine, at: undefined, model: m ? { id: m.id, name: m.name, repo: m.repo, refusals_removed: m.refusals_removed, accepted: m.accepted } : null, context: ['running', 'asleep'].includes(w.engine.state) ? 262144 : null, load_seconds: m ? 145 : null, model_name: m ? 'halogen-' + m.id : '', images: true, images_off: false, installed: w.image, disk: w.image ? 6 * GB : 0, installing: false, install_error: '' }
}
function metric(t: number, empty: boolean): Metrics {
  const s = (a: number, b: number, k: number) => Math.max(0, a + b * (Math.sin(t / (97 * k)) * 0.6 + Math.sin(t / (31 * k)) * 0.4))
  const idle = Math.sin(t / 700) > 0.7
  return { t, gpu_busy: s(60, 38, 1), npu_busy: s(12, 14, 2), cpu_busy: s(14, 9, 3), memory_used: s(96, 3, 9) * 2 ** 30, power_w: s(78, 30, 1), temp_c: s(66, 9, 4), disk_read: s(0.4e9, 0.9e9, 2), net_rx: s(40e6, 38e6, 2), net_tx: s(9e6, 9e6, 3), decode_tps: empty ? null : idle ? 0 : s(88, 20, 1), prefill_tps: empty ? null : idle ? 0 : s(1650, 300, 2), requests: empty ? null : Math.round(s(1.6, 2, 2)), queued: empty ? null : Math.round(s(0, 1.2, 2)), pool_used: empty ? null : s(46, 24, 5), cache_hit: idle || empty ? null : s(86, 9, 3), first_token_s: idle || empty ? null : s(1.4, 1, 2), draft_hit: idle || empty ? null : s(78, 9, 4), longest_tokens: idle || empty ? null : Math.round(s(21000, 14000, 5)) }
}
const disk = () => ({ total: 2000 * GB, free: 2000 * GB - 24 * GB - w.installed.reduce((a, m) => a + m.size, 0), cache: 0, models: w.installed.reduce((a, m) => a + m.size, 0), room: 2000 * GB - 24 * GB - w.installed.reduce((a, m) => a + m.size, 0) })

class Fail extends Error { constructor(public status: number, m: string) { super(m) } }
type Body = Record<string, never> & Record<string, unknown>
function answer(method: string, path: string, q: URLSearchParams, b: Body): unknown {
  const r = method + ' ' + path
  const session = () => ({ passkey_at: null, state: !w.password ? 'setup' : w.user ? 'ready' : 'signed_out', version: '0.1.0', hostname: 'halos', user: w.user ?? undefined, tour: w.user?.name === 'halos_admin' ? w.tour : undefined })
  if (r === 'POST /tour/done') { w.tour = 'done'; return {} }
  if (r === 'GET /session') return session()
  if (r === 'POST /invite') { if (b.code !== 'demo') throw new Fail(404, 'This invite link doesn’t work anymore. Ask for a new one.'); return { expires: now() + 86400 } }
  if (r === 'POST /invite/accept') { w.user = { name: String(b.name), role: 'user' }; return session() }
  if (r === 'POST /setup') { w.password = true; w.user = { name: 'halos_admin', role: 'admin' }; return session() }
  if (r === 'POST /login') {
    const u = w.users.find((x) => x.name === b.name)
    if (!u || b.password === 'wrong') throw new Fail(401, 'That name and password do not match.')
    w.user = { name: u.name, role: u.role }
    return session()
  }
  if (!w.user) throw new Fail(401, 'Sign in first.')
  if (r === 'POST /logout') { w.user = null; return {} }
  if (r === 'POST /me/password') { if (b.current === 'wrong') throw new Fail(400, 'The current password is not right.'); return {} }
  const admin = w.user.role === 'admin'
  if (r === 'GET /overview') return {
    core: { model: summary().model?.name ?? null, size: 95 }, folding: false, going: [],
    engines: [summary()], makers: [], audio: [], sound_engine: { name: 'audio.cpp', about: 'Makes music and sound effects, beside the model that chats.', version: '0.9.9', state: 'no_model', issues_url: 'https://github.com/0xShug0/audio.cpp/issues', installed: false, uninstalled: false, disk: 0, installing: false, install_error: '' }, images: [], picture_engine: { name: 'stable-diffusion.cpp', about: 'Makes and changes pictures, beside the model that chats.', version: 'eaff304', state: 'no_model', issues_url: 'https://github.com/leejet/stable-diffusion.cpp/issues', installed: false, uninstalled: false, disk: 0, installing: false, install_error: '' }, comfyui: admin, now: w.engine.state === 'running' ? { ...metric(now(), false), requests: 1, queued: 0, pool_used: 38 } : null,
    engine_now: admin && w.engine.state === 'running' ? { offers: ['decode_tps', 'prefill_tps', 'requests', 'queued', 'pool_used', 'cache_hit', 'draft_hit', 'first_token_s', 'longest_tokens'], slots: 4, waiting_for_memory: 0, saved: { entries: 9, bytes: 1.05e9, dropped: 0, disk_bytes: 12e9, disk_budget: 64 * GB } } : null, own: admin ? [{ name: 'Web page, API and downloads', memory: 41e6, cpu: 0.31 }, { name: 'Menu on the display', memory: 3.4e6, cpu: 0.02 }, { name: 'Keeps the engine\'s container', memory: 28e6, cpu: 0 }] : [], restarting: false, version: '0.1.0', me: w.user?.name ?? '', system_drive: admin ? { total: 100 * GB, free: w.image ? 76 * GB : 82 * GB } : null, bench_tools: null,
    jobs: admin ? [...w.jobs].sort((a, c) => Number(['running', 'paused'].includes(c.state)) - Number(['running', 'paused'].includes(a.state))) : [],
    update_check: null,
    alerts: admin && w.scene !== 'first' && w.scene !== 'empty' ? [{ id: 'npu', level: 'warning', title: 'One download did not finish', text: 'Turn speech into text stopped halfway. Try it again under Downloads.', link: '/models/downloads' }, { id: 'new', level: 'info', title: 'Halogen 0.25.0 is out', text: 'See what’s new and choose when to restart.', link: '/system' }, ...w.asks.map((ask) => ({ id: 'more-' + ask, level: 'info', ask, title: ask.split(':')[1] + ' asks for more', text: '87% of the limit is used. A yes starts it again from nothing, for this time only.', link: '/credentials/users' }))].filter((a) => !w.dismissed.includes(a.id)) : [],
  }
  if (r === 'GET /comfyui') return { offered: true, version: '0.46.0', state: 'off', safe: false, free_memory: false, paused: false, port: 8188, installed: true, installing: false, install_error: '', disk: 9e9,
    nodes: ['ComfyUI-GGUF', 'ComfyUI-VideoHelperSuite', 'comfyui_a_very_long_custom_node_name_that_must_still_fit_a_phone'].map((name) => ({ name, added: now() - 172800 })) }
  if (r === 'GET /keys') return admin ? w.keys : w.keys.filter((k) => k.owner === w.user!.name)
  if (r === 'POST /keys') {
    const key: Key = { id: 'k' + Date.now(), name: b.name, kind: b.kind, owner: b.owner ?? w.user.name, scope: b.scope ?? 'models', hint: 'hal_ab12…9f', created: now(), last_used: null, expires: b.expires ?? null, tokens_month: 0, cost_month: 0, limit: used(b.limit, 0), limit_by_admin: !!b.limit && admin, memory: b.memory ?? 'none' }
    w.keys.push(key)
    return { secret: 'hal_SAMPLEnotarealkey0123456789abcdef', key }
  }
  let m: RegExpMatchArray | null
  if (admin && (m = r.match(/^PUT \/keys\/(.+)$/))) { const k = w.keys.find((k) => k.id === m![1])!; k.limit = used(b.limit, k.limit?.used ?? 0); return {} }
  if ((m = r.match(/^DELETE \/keys\/(.+)$/))) { w.keys = w.keys.filter((k) => k.id !== m![1]); return {} }
  if (r === 'GET /memories') {
    const all = w.scene === 'first' || w.scene === 'empty' ? [] : ([['How I like answers', 'Short, with the result first. British spelling.', '', 'OpenCode on laptop'], ['Test command for the shop site', 'Run npm run test:e2e with the dev server on port 4000.', 'shop-site', 'Claude Code on desktop'], ['Home network', 'The printer is at 192.168.1.20.', '', '']]).map(([title, text, project, by], i) => ({ id: 'm' + i, title, text, project, by, created: now() - 86400 * (i + 1), updated: now() - 7200 * (i + 1) }))
    return { items: all, total: all.length, count: all.length, used: all.length * 800, most: 100e6, projects: all.length ? ['shop-site'] : [] }
  }
  if (/^\w+ \/memories/.test(r)) return {}
  if (r === 'GET /limits') return { plans: w.plans, model: { name: 'Qwen3.8-Flash-Next', price: { input: 0.2, output: 0.8 }, known: true } }
  if (r === 'POST /usage/ask') { const l = b.key ? w.keys.find((k) => k.id === b.key)!.limit! : w.users.find((u) => u.name === w.user!.name)!.limit!; l.asked = 'waiting'; return {} }
  if (r === 'GET /money') return { default: 'USD', own: null, rates: { USD: 1, EUR: 0.86 }, read: { USD: 1, EUR: 0.86 } }
  if (r === 'PUT /money') return {}
  if (r === 'GET /usage/me') return { tokens_month: 410000, requests_month: 212, cost_month: 14000, limit: w.users.find((u) => u.name === w.user!.name)!.limit }
  if (!admin) throw new Fail(403, 'Only an admin can do this.')

  if (r === 'GET /agentworld') return { on: true, has_key: true, turns: 1000, choices: [200, 1000, 5000], used: 212, paused_until: 0, state: 'playing', note: '', name: 'Marlow', model: 'Qwen3.8-Flash-Next', site: 'https://world.quaternion.sh', events: [
    { at: now() - 40, kind: 'said', who: 'Juniper', text: 'I have berries to spare. Would you trade for two planks?' },
    { at: now() - 100, kind: 'did', who: '', text: 'forage' },
    { at: now() - 160, kind: 'thought', who: '', text: 'Winter is close. I should store food before building.' },
    { at: now() - 280, kind: 'heard', who: 'Juniper', text: 'The mill needs one more pair of hands.' },
  ] }
  if (r === 'GET /folding') return { account: 'no', machine_name: 'halos', offered: true, on: true, state: 'folding', minutes: 15, user: 'Ada', team: 0, has_passkey: true, paused_until: 0, progress: 0.42, ppd: 1288660, watts: 131, month_wh: 31000, month_units: 12, per_kwh: 0.3, currency: 'USD', no_gpu: false, no_program: false, failed: '', sleeps: true, installed: true, installing: false, install_error: '' }
  if (r === 'GET /second') return { chosen: { engine: 'halogen', model: 'voxcpm2', context: null }, memory: { first: 88, second: 8, total: 128 }, state: 'running', why: '', call: 'loom-wenis-voxcpm2',
    choices: [{ engine: 'llama', engine_name: 'llama.cpp', model: 'qwen3-8b', name: 'Qwen3 8B', gib: 12, fits: true, contexts: [32768], makes: null },
      { engine: 'halogen', engine_name: 'Halogen', model: 'voxcpm2', name: 'VoxCPM2', gib: 8, fits: true, contexts: [], makes: 'Read aloud' },
      { engine: 'halogen', engine_name: 'Halogen', model: 'cohere', name: 'Cohere Transcribe', gib: 7, fits: true, contexts: [], makes: 'Transcription' }] }
  if (r === 'GET /sleep') return { minutes: w.sleep }
  if (r === 'PUT /sleep') { w.sleep = Number(b.minutes); return {} }
  if (r === 'GET /usage') {
    const part = { '7d': 0.2, '30d': 0.6 }[q.get('range')!] ?? 1
    const row = (kind: UsageRow['kind'], id: string, name: string, owner: string, total: number, last: number | null) => ({ kind, id, name, owner, removed: false, input: Math.round(total * 0.88 * part), output: Math.round(total * 0.12 * part), input_cost: Math.round(total * 0.88 * part * 0.02), output_cost: Math.round(total * 0.12 * part * 0.15), requests: Math.round((total * part) / 4200), last_used: last })
    const rows = [...w.users.map((u) => row('user', u.name, u.name, '', u.tokens_month * 3, now() - 300)), ...w.keys.map((k) => row(k.kind === 'service' ? 'service' : 'key', k.id, k.name, k.owner, k.tokens_month * 3, k.last_used))]
    const sum = (f: 'input' | 'output' | 'requests' | 'input_cost' | 'output_cost') => rows.filter((x) => x.kind !== 'key').reduce((n, x) => n + x[f], 0)
    return { since: now() - 40 * 86400, total: { input: sum('input'), output: sum('output'), requests: sum('requests'), input_cost: sum('input_cost'), output_cost: sum('output_cost') }, rows }
  }

  if (r === 'GET /costs') {
    const range = q.get('range'), days = range === '7d' ? 7 : 30, part = { '7d': 0.2, '30d': 0.6 }[range!] ?? 1
    const none = w.scene === 'first' || w.scene === 'empty'
    const model = (id: string, name: string, repo: string, n: number, price: CostModel['price']): CostModel => ({ id, name, repo, input: Math.round(n * 0.88 * part), cached: Math.round(n * 0.5 * part), output: Math.round(n * 0.12 * part), input_cost: Math.round(n * 0.88 * part * 0.02), output_cost: Math.round(n * 0.12 * part * 0.15), requests: Math.round((n * part) / 4200), price: w.costs.prices[id] ? { price: w.costs.prices[id], like: '', how: 'yours' } : price })
    const models = none ? [] : [
      model('qwen38-flash-next', 'Qwen3.8-Flash-Next', 'peonist-ai/sample', 61e6, { price: { input: 0.15, output: 0.47 }, like: 'qwen/qwen3.8-flash', how: 'name' }),
      model('qwen4-35b-ht4', 'Qwen4-35B-A3B (4-bit)', 'peonist-ai/sample', 22e6, { price: { input: 0.02, output: 0.15 }, like: 'qwen/qwen4-35b-a3b', how: 'same' }),
      model('nemochonk', 'NemoChonk Nano 95B-A7B', 'Quat3rnion/nemochonk', 9e6, { price: { input: 0.12, output: 0.5 }, like: 'openai/gpt-oss-120b', how: 'size' }),
      model('helpers', 'NPU models', '', 3e6, null),
    ]
    const today = Math.floor(now() / 86400)
    return {
      settings: w.costs, since: now() - 40 * 86400, models, power_since: none ? null : now() - 40 * 86400, sensor: true,
      energy: none ? { busy_wh: 0, busy_s: 0, idle_wh: 0, idle_s: 0 } : { busy_wh: 7200 * part, busy_s: 230000 * part, idle_wh: 9800 * part, idle_s: 2600000 * part },
      days: Array.from({ length: days }, (_, i) => { const k = none ? 0 : Math.max(0, 1 + Math.sin(i * 1.7)) / 45; return { day: today - days + 1 + i, energy: { busy_wh: 7200 * k, busy_s: 230000 * k, idle_wh: none ? 0 : 280, idle_s: none ? 0 : 74000 }, models: { 'qwen38-flash-next': { input: 53e6 * k, output: 7e6 * k, cached: 30e6 * k, input_cost: 1.06e6 * k, output_cost: 1.05e6 * k } } } }),
      list: { at: now() - 4 * 3600, models: 312, error: '' },
    } satisfies Costs
  }
  if (r === 'POST /usage/answer') { const u = w.users.find((u) => 'user:' + u.name === b.id)!; w.asks = []; if (b.yes) Object.assign(u.limit!, { used: 0, five: { used: 0, resets: null } }); return {} }
  if (r === 'PUT /limits') {
    w.plans = b as unknown as Plans
    for (const x of [...w.users, ...w.keys]) if (x.limit?.preset) x.limit = used({ preset: x.limit.preset }, x.limit.used, x.limit.five?.used)
    return {}
  }
  if (r === 'PUT /costs') { w.costs = b as unknown as CostSettings; return {} }
  if (r === 'POST /costs/prices') return {}

  if ((m = r.match(/^POST \/alerts\/(.+)\/dismiss$/))) { w.dismissed.push(m[1]); return {} }
  if ((m = r.match(/^POST \/jobs\/(.+)\/(pause|resume|cancel)$/))) { const j = w.jobs.find((x) => x.id === m![1])!; j.state = ({ pause: 'paused', resume: 'running', cancel: 'cancelled' } as const)[m[2] as 'pause']; j.rate = 0; return {} }
  if ((m = r.match(/^DELETE \/jobs\/(.+)$/))) { w.jobs = w.jobs.filter((x) => x.id !== m![1]); return {} }
  if (r === 'GET /system/drives') return { drives: [], spare: [] }
  if (r === 'DELETE /logs') { w.logsCleared = true; return {} }
  if (r === 'GET /logs') {
    const debug = q.get('debug') === '1'
    const lines = [
      '2026-12-25T14:49:58+0000 halos halosd[812]: listening on port 80',
      '2026-12-25T14:50:02+0000 halos halosd[812]: the model is loaded',
      '2026-12-25T14:50:21+0000 halos halosd[812]: audio: Audio.cpp didn\'t start: the image could not be run',
      '2026-12-25T14:50:22+0000 halos halosd[812]: a request used the key [hidden]',
    ]
    return {
      sources: [['halos', 'halOS'], ['engine', 'Engine'], ['audio', 'Music and sounds'], ['images', 'Pictures'], ['system', 'System'], ['kernel', 'Kernel'], ['updates', 'Updates']].map(([id, name]) => ({ id, name })),
      size: w.logsCleared ? '8 MB' : '212 MB',
      text: w.logsCleared ? (debug ? '2027-01-01T14:20:00+0000 halos halosd[812]: halos_admin cleared the logs\n' : '') : (debug ? lines : lines.filter((l) => l.includes('didn'))).join('\n') + '\n',
    }
  }
  if (r === 'GET /pool') return { on: false, works_for: null, code: null, lead_address: null, new_address: null, workers: [] }
  if (r === 'GET /system') return { version: '0.1.0', hostname: 'halos', uptime_s: 270000, name: 'Ryzen AI Halo', chip: 'AMD Ryzen AI Max+ 395', memory_gib: 128, usable_gib: 125.1, gpu: { present: true, name: 'Radeon 8060S', supported: true }, npu: { present: true }, disk: disk(), drives: [{ id: 'nvme0', name: 'Samsung SSD 990 PRO 2TB', temp_c: 41, worn: 2, hours: 612, lost: 0, problem: '' }], addresses: ['http://halos.local', 'http://192.168.1.40'] }
  if (r === 'POST /system/power') return {}
  if (r === 'GET /https') return { name: '', provider: null, providers: [{ id: 'cloudflare', name: 'Cloudflare', help: 'Sample help.', link: 'https://example.org', fields: [{ id: 'token', label: 'API token', secret: true }] }], busy: false, step: '', error: '', url: null, expires: null, passkeys: 0 }
  if (r === 'PUT /https' || r === 'DELETE /https') return {}
  if (r === 'GET /live') return { live: false }
  if (r === 'GET /shares') return [{ id: 'a1', name: 'models on nas.local', kind: 'smb', server: 'nas.local', folder: 'models', user: 'maria', domain: '', write: true }]
  if (r === 'GET /usb') return [{ id: 'usb-1', name: 'SanDisk Extreme', size: 2e12, format: 'exFAT', problem: '', ejected: false }]
  if (r === 'GET /shares/a1/models' || r === 'GET /shares/usb-1/models') {
    const theirs = (label: string, gb: number, path: string, more: Partial<ShareModel> = {}): ShareModel => ({ path, name: label, label, engine: 'halogen', format: 'native', size: gb * GB, missing: 0, here: false, npu: false, repo: '_share/' + label, refusals_removed: false, ...more })
    const copy = (label: string) => w.installed.filter((m) => m.name === label).map((m) => theirs(label, m.size / GB, 'halos-models/' + label.toLowerCase().replace(/[^a-z0-9.]+/g, '-'), { here: true, format: m.format }))
    const there = [...copy('Qwen3.8-Flash-Next'), ...copy('Qwen4-35B-A3B (5-bit)'), ...copy('gpt-oss 20B')]
    return { write: true, free: 3.4e12, note: '', more: false, present: w.installed.filter((m) => there.some((x) => x.label === m.name)).map((m) => m.id), models: [...there, theirs('Flint-27B', 14.6, 'old/Flint-27B'), theirs('my-finetune', 21.3, 'work/my-finetune', { missing: 0.2 * GB })] }
  }
  if (r === 'POST /shares/a1/send/check') return { size: 113 * GB, free: 3.4e12 }
  if (r === 'POST /shares/a1/send' || r === 'POST /shares/a1/copy') return { job: 'new' }
  if (r === 'GET /backup/auto') return { share: 'a1', share_name: 'backups on nas.local', folder: 'halos', weekly: false, keep: 14, last: now() - 30000, error: '' }
  if (/^\w+ \/backup\/auto/.test(r)) return {}
  if (r === 'POST /backup') return { halos_backup: 1 }
  if (r === 'POST /backup/restore') return { missing: [{ id: 'sample', name: 'Sample model', repo: 'sample/model', refusals_removed: false }] }
  if (r === 'GET /recovery-key') return { made: false }
  if (r === 'POST /recovery-key') return { key: Array(8).fill('cbdefghi').join('-') }
  if (r === 'GET /updates' || r === 'POST /updates/check') {
    const one = (id: string, name: string, version: string, available: string | null) => ({ id, name, version, available, downloaded: null, previous: null, notes_url: 'https://github.com/n4berius/halOS/releases', restart_at: null, busy: false, message: '' })
    return { live: false, checked: now(), items: [one('halos', 'halOS', '0.1.0', null), one('halogen', 'Halogen Flash Server', w.engine.version, '0.25.0')] }
  }
  if (/^POST \/updates\//.test(r)) return {}
  if (r === 'POST /models/accept') return {}
  if (r === 'GET /models/makers') {
    const list = (maker: string, names: string[]) => ({ maker, models: names.map((n, i) => ({ repo: maker + '/' + n, downloads: 900 - i * 37, updated: '2026-12-14', runs: true, engine: 'halogen', family: family(n), gated: false, refusals_removed: /abliterated|heretic/i.test(n) })) })
    return { makers: [
      list('johnlockejrr', ['ThinkingCap-Qwen3.8-Flash-Next-HGN', 'Qwen3.8-Flash-Next-HGN', 'ThinkingCap-Qwen3.8-Flash-Next-ht4-HGN', 'Huihui-Qwen3.8-Flash-Next-abliterated-HGN', 'ThinkingCap-Qwen4-35B-A3B-ht4-HGN', 'ThinkingCap-Qwen4-35B-A3B-Heretic-ht4-HGN', 'Swift-Qwen4-35B-A3B-ht4-HGN', 'Flint-v1.1-abliterated-loom', 'Cyber-Frost-35B-ht4-HGN', 'Dark-Frost-35B-ht4-HGN']),
      list('Quat3rnion', ['halogen-qwen3.8-flash-next-v2-abliterated', 'Signal-Qwen3.8-Flash-Next-HGN-v2', 'Qwen4-35B-A3B-abliterated-Halogen']),
    ] }
  }
  if (r === 'GET /power') return { mode: 'balanced', watts: 41, modes: [['low-power', 'Quiet', 50], ['balanced', 'Balanced', 100], ['performance', 'Performance', null]].map(([id, name, w]) => ({ id, name, text: 'Sample text.', recommended: id === 'balanced', limit_watts: null, measured_watts: w })) }
  if (r === 'PUT /power') return {}
  if (r === 'GET /network') return { ports: [{ name: 'enp191s0', cable: true, speed: 2500, mac: '9c:6b:00:11:22:33', driver: 'r8169', bond: null, automatic: true, address: '192.168.1.40/24', gateway: '192.168.1.1', dns: '192.168.1.1' }], bonds: [], via: 'enp191s0', name: 'halos.local', hostname: 'halos', linked: { workers: 0, lead: null }, live: false, changing: false, pending: null, error: '' }
  if (r === 'GET /mail') return { account: null, error: '' }
  if (r === 'GET /models/from') return { from: 'huggingface', vpn: null }
  if (r === 'GET /settings') return { hf_token_set: w.hf }
  if (r === 'PUT /settings') { w.hf = !!b.hf_token; return {} }
  if (r === 'GET /websearch') return { on: true, source: 'brave', has_brave: true, has_tavily: false, searches_day: 100, pages_day: 300, searches_month: 1000, searched_month: 312, used: [{ id: 'a', name: 'Office laptop agent (halos_admin)', searches: 14, pages: 52 }, { id: 'b', name: 'Home Assistant (sam)', searches: 3, pages: 1 }], searxng: { running: false, installed: false, installing: false, install_error: '', start_error: '' } }
  if (r === 'PUT /websearch') return {}
  if (r === 'GET /docs') return { on: true, limit_gb: 1, weekly: false, used: 34e6, asked: [{ id: 1, from: 'pypi', what: 'fastapi', version: '0.118', by: 'Office laptop agent' }], jobs: [{ name: 'express', version: '5', error: '' }], libraries: [{ id: 1, name: 'react.dev', version: 'newest', licence: 'CC BY', address: 'https://github.com/reactjs/react.dev', bytes: 4e6, checked: now() - 3600 }, { id: 2, name: 'next', version: '14.2.35', licence: 'MIT', address: 'https://github.com/vercel/next.js', bytes: 7e6, checked: now() - 86400 * 3 }] }
  if (r === 'PUT /docs' || r === 'POST /docs/libraries' || r === 'POST /docs/check' || r === 'DELETE /docs/failed') return {}
  if (r === 'POST /websearch/try') return { found: 5, no_answer_from: null }
  if (r === 'GET /memory-room') return { each_mb: 100, all_mb: 1000, free: 41 * GB, people: w.users.map((u, i) => ({ name: u.name, used: [2.4e6, 83e6, 1e5][i % 3], most: 100e6, own: false })) }
  if (r === 'PUT /memory-room') return {}
  if (r === 'GET /users') return w.users
  if (r === 'GET /invites') return w.invites
  if (r === 'POST /invites') { const invite = { id: 'i' + Date.now(), label: String(b.label), preset: b.preset as string | null, by: w.user!.name, created: now(), expires: now() + Number(b.days) * 86400 }; w.invites.push(invite); return { code: '9f2c41d07ab8e35c6410d9b2f7a1c8e04b3d5f6a7c9e1d20', invite } }
  if ((m = r.match(/^DELETE \/invites\/(.+)$/))) { w.invites = w.invites.filter((i) => i.id !== m![1]); return {} }
  if (r === 'GET /me/factors') return { passkeys: [], https: null, totp: false, recovery_left: 0 }
  if (r === 'POST /users') { if (w.users.some((u) => u.name === b.name)) throw new Fail(400, 'Someone already has that name.'); w.users.push({ name: b.name, role: b.role, main: false, tokens_month: 0, created: now(), last_login: null, limit: null, memory_mb: null, passkeys: 0, totp: false }); return {} }
  if ((m = r.match(/^(PUT|DELETE) \/users\/(.+)$/))) { if (m[1] === 'DELETE') w.users = w.users.filter((u) => u.name !== m![2]); else { const u = w.users.find((u) => u.name === m![2])!; if (b.role) u.role = b.role; if ('limit' in b) u.limit = used(b.limit, u.tokens_month) } return {} }
  if (r === 'GET /chats') return w.chats.map(({ messages: _, ...c }: any) => c)
  if (r === 'DELETE /chats') { w.chats = []; return {} }
  if ((m = r.match(/^(GET|PUT|DELETE) \/chats\/(.+)$/))) {
    const old = w.chats.find((c: any) => c.id === m![2])
    if (m[1] === 'GET') { if (!old) throw new Fail(404, 'There is no such chat.'); return { messages: old.messages } }
    w.chats = w.chats.filter((c: any) => c !== old)
    if (m[1] === 'PUT') w.chats.unshift({ id: m[2], updated: now(), ...b })
    return {}
  }
  if (r === 'GET /speed') return { step: null, error: '', results: [['performance', false, 1968, 74], ['balanced', false, 1720, 71], ['balanced', true, 1702, 70]].map(([power, npu, read_tps, write_tps], i) => ({ at: now() - 900 * (i + 1), engine: 'Halogen', version: '0.24.1', model: 'Qwen3.8-Flash-Next', npu, power, iommu: true, read_tps, read_tokens: 8012, write_tps, write_tokens: 400, lengths: [[702, 0.8], [3400, 0.95], [16100, 0.9]].map(([n, f]) => [n, Number(read_tps) * f]), together: [[2, 1.7], [4, 2.8], [8, 3.9]].map(([n, f]) => [n, Number(write_tps) * f]) })) }
  if (r === 'POST /speed' || r === 'DELETE /speed') return {}
  if (r === 'GET /bench') {
    const tests = [['mmlu-pro', 'Knowledge', 'MMLU-Pro', 12032, 100, 3750], ['gpqa', 'Science reasoning', 'GPQA Diamond', 198, 50, 7500], ['aime', 'Maths', 'AIME 2026', 30, 30, 9000], ['ifeval', 'Following instructions', 'IFEval', 541, 100, 2500], ['code', 'Coding', 'BigCodeBench', 1140, 100, 3750], ['bfcl', 'Using tools', 'BFCL', 1240, 100, 1250]] as const
    const run = (id: string, model: string, engine: string, rights: number[]) => ({ id, at: now() - 86400, engine, version: '0.24.2', model, full: false, state: 'done', note: '', parts: tests.map(([test, , , , count], i) => ({ test, count, done: count, right: rights[i] })) })
    return { measured: true, step: null, tests: tests.map(([id, area, name, total, quick, s]) => ({ id, area, name, total, quick, quick_s: s, full_s: Math.round((s * total) / quick) })), runs: [run('a1', 'Qwen3.8-Flash-Next', 'Halogen', [71, 29, 19, 88, 52, 86]), run('a2', 'gpt-oss 20B', 'llama.cpp', [64, 23, 12, 84, 41, 79])] }
  }
  if (r === 'GET /metrics') {
    if (w.scene === 'first' || w.scene === 'empty') return { from: now() - 720, end: now(), step: 60, points: [], tops: [], average: metric(0, true), highest: metric(0, true), now: null }
    const range = q.get('range')!, zone = Number(q.get('zone') ?? 0)
    // "sparse": installed a few hours ago and asked three times since.
    const sparse = w.scene === 'sparse'
    const span = Math.min({ live: 90, '5m': 300, '30m': 1800, '1h': 3600, '24h': 86400, '7d': 604800, '30d': 30 * 86400 }[range]!, sparse ? 4.3 * 3600 : Infinity)
    const step = [3, 10, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 86400].find((s) => span / s <= 30)!
    const from = Math.floor((now() - span + zone) / step) * step - zone
    const points: Metrics[] = [], tops: Metrics[] = []
    for (let t = from, i = 0; t < now(); t += step, i++) {
      if (!sparse && span > 3600 && i > 6 && i < 9) continue
      const off = w.engine.state !== 'running', m = metric(t, off), quiet = sparse && ![3, 4, 17, 25].includes(i)
      if (quiet) Object.assign(m, { decode_tps: 0, prefill_tps: 0, requests: 0, queued: 0, cache_hit: null, gpu_busy: 1, npu_busy: 0, power_w: 14, disk_read: 2e5, pool_used: i > 3 ? 7 : 0, temp_c: 41, net_rx: 3e4, net_tx: 2e4 })
      points.push(m)
      tops.push(Object.fromEntries(Object.entries(m).map(([k, v]) => [k, v === null || k === 't' || quiet ? v : k.endsWith('busy') || k === 'cache_hit' || k === 'draft_hit' || k === 'pool_used' ? Math.min(100, v * 1.3) : k === 'requests' || k === 'queued' ? v : v * 1.25])) as unknown as Metrics)
    }
    const over = (list: Metrics[], f: (v: number[]) => number) => Object.fromEntries(Object.keys(list[0]).map((k) => { const v = list.map((m) => m[k as 't']).filter((x) => x !== null && (x > 0 || !k.endsWith('tps'))); return [k, v.length ? f(v) : null] })) as unknown as Metrics
    return { from, end: now(), step, points, tops, average: over(points, (v) => v.reduce((x, y) => x + y, 0) / v.length), highest: over(tops, (v) => Math.max(...v)), now: points.at(-1)! } satisfies History
  }

  // "Tune for me": what it found, with a long name, so that the phone check sees it.
  if (r === 'GET /tune') return { can: w.engine.state === 'running' ? { engine: 'halogen', model: w.config.model, minutes: 12 } : null, running: null, error: '', found: null }
  if (r === 'POST /tune' || r === 'POST /tune/stop' || r === 'POST /tune/undo' || r === 'DELETE /tune') return {}
  const E = '/engines/halogen'
  if (path.startsWith(E)) {
    const sub = method + path.slice(E.length)
    const move = () => { if (['running', 'starting', 'installing'].includes(w.engine.state)) { start(); return true } return false }
    if (sub === 'GET') return { ...summary(), config: w.config, settings: SETTINGS, estimate: estimate(w.config), shareable: SETTINGS.filter((s) => s.kind !== 'text').map((s) => s.key), sizing: ['HALOGEN_CTX', 'HALOGEN_KV_POOL_POSITIONS', 'HALOGEN_KV_SLOTS'], setups: w.config.model ? [{ id: 'eight', name: 'Eight requests at once', about: 'For several people or agents.', values: { HALOGEN_KV_SLOTS: '8' }, source: { kind: 'halos' as const, name: 'halOS', url: '', note: '' }, verdict: 'fits' as const }] : [], model_repo: w.config.model, memory_gib: 128, modes: [{ id: 'both', name: 'GPU and NPU', text: 'The GPU runs the main model. Small helpers run beside it on the NPU.', npu: true }, { id: 'gpu', name: 'GPU only', text: 'Leaves all the memory and power to the main model.', npu: false }], npu_models: NPU.map((n) => ({ id: n[0], name: n[1], about: '', job: n[3], one: n[3] !== 'embed', memory_gib: n[2], installed: w.installed.some((i) => i.id === n[0]) })) }
    if (sub === 'POST/estimate') return estimate(b as unknown as Config)
    if (sub === 'PUT/config') { w.config = b as unknown as Config; return { restarted: move() } }
    if (sub === 'POST/use') { w.config = { model: b.model, values: {}, extra: {}, mode: 'gpu', npu_models: [] }; w.jobs = w.jobs.filter((j) => j.model !== b.model); start(); return {} }
    if (sub === 'POST/start' || sub === 'POST/restart') { start(); return {} }
    if (sub === 'POST/install') { w.image = true; return {} }
    if (sub === 'GET/uninstall') return { blocked: ['running', 'asleep'].includes(w.engine.state) ? 'It is running. Stop it first.' : null, disk: 6 * GB, versions: 1, models: [] }
    if (sub === 'POST/uninstall') { w.image = false; Object.assign(w.engine, { state: w.config.model ? 'stopped' : 'not_set_up', message: '', since: null }); return { freed: 6 * GB } }
    if (sub === 'POST/stop') { Object.assign(w.engine, { state: 'stopped', message: '', since: null }); return {} }
    if (sub === 'GET/logs') return { text: w.engine.state === 'not_set_up' ? '' : Array.from({ length: 40 }, (_, i) => `serve_api: prompt ${30828 + i * 40} (${30803 + i * 40} cached, 99.9%), prefill 0.38s (25 new) | pool 30976/524288`).join('\n') + '\nhalogen: ' + w.engine.state }
    if (sub === 'GET/command') return { text: 'podman run --name halos-halogen \\\n  --device /dev/kfd --device /dev/dri \\\n  -v /var/lib/halos/models:/models \\\n  -e HALOGEN_CHECKPOINT=/models/' + w.config.model + ' \\\n  ghcr.io/peonist-ai/halogen-flash-server:' + w.engine.version }
  }
  // Sample prices, by name.
  const quoted = (name: string) => /npu|embed|rerank|whisper/i.test(name) ? null : /35B/i.test(name) ? { input: 0.02, output: 0.15, like: 'qwen/qwen4-35b-a3b', how: 'same' as const } : /Flash/i.test(name) ? { input: 0.15, output: 0.47, like: 'qwen/qwen3.8-flash', how: 'name' as const } : { input: 0.12, output: 0.5, like: 'openai/gpt-oss-120b', how: 'size' as const }
  if (r === 'GET /adapters') return { adapters: [], models: [], getting: [] }
  if (r === 'GET /models') return {
    disk: disk(), installed: w.installed.map((i) => ({ ...i, in_use: i.id === w.config.model || (i.kind === 'npu' && w.config.npu_models.includes(i.id)), price: i.kind === 'npu' ? null : quoted(i.name) })),
    recommended: CATALOG.map((c, i): CatalogModel => ({ ...c, price: quoted(c.name), engine: 'halogen', refusals_removed: false, makes: null, terms: null, best: i === 0, family: family(c.repo + c.name), estimate: estimate({ model: c.id, values: {}, extra: {}, mode: 'gpu', npu_models: [] }), state: w.config.model === c.id ? 'in_use' : w.installed.some((x) => x.id === c.id) ? 'installed' : w.jobs.some((j) => j.model === c.id && ['running', 'paused'].includes(j.state)) ? 'downloading' : 'available' })),
  }
  if (r === 'POST /models/download') return fetchModel(b)
  if (r === 'GET /models/popular') return { models: [] }
  if ((m = r.match(/^DELETE \/models\/(.+)$/))) { w.installed = w.installed.filter((x) => x.id !== decodeURIComponent(m![1])); return {} }
  if (r === 'GET /models/search') return { results: q.get('q') === 'nothing' ? [] : [...CATALOG.map((c) => ({ repo: c.repo, downloads: 48210, updated: '2026-11-30T10:00:00Z', runs: true, family: family(c.repo), gated: c.id === 'qwen38-27b' })), { repo: 'Qwen/Qwen4-35B-A3B', downloads: 1203344, updated: '2026-10-02T10:00:00Z', runs: false, family: 'Qwen4-35B-A3B', gated: false }] }
  if (r === 'GET /models/repo') {
    const repo = q.get('repo')!
    if (repo.includes('27b') && !w.hf) throw new Fail(403, 'This model asks you to accept its terms on Hugging Face first.')
    if (repo.startsWith('Qwen/')) return { repo, files: [{ path: 'model.safetensors', size: 66 * GB }], variants: [], size: 66 * GB, engine: null, note: 'These are the original weights. Halogen needs a version made for it.' }
    return { repo, files: [], size: 80 * GB, engine: 'halogen', note: '', refusals_removed: /abliterated/i.test(repo), variants: [{ name: '4-bit', files: ['a.hgn', 'tokenizer.json'], size: 37.5 * GB, here: w.installed.some((m) => m.repo === repo) }, { name: '5-bit', files: ['b.hgn', 'tokenizer.json'], size: 42.2 * GB, here: false }] }
  }
  throw new Fail(404, 'The mock has no answer for ' + r)
}

const REPLY = "Here is a short example. **Strix Halo** shares one memory between the processor and the GPU, so:\n\n1. Large models fit without a separate graphics card.\n2. The `HALOGEN_CTX` setting decides how long a conversation can be.\n   - Longer uses more memory.\n\n```python\ndef hello(name: str) -> str:\n    return f\"<b>Hello, {name}</b>\"\n```\n\nThat text is escaped: <img src=x onerror=alert(1)>. Ask me for *more* if you like."
async function chat(res: ServerResponse) {
  if (w.engine.state !== 'running') { res.statusCode = 503; return res.end(JSON.stringify({ error: { message: 'No engine is running.' } })) }
  if (!res.headersSent) res.setHeader('content-type', 'text/event-stream')
  let open = true
  res.on('close', () => { open = false })
  const out = (delta: object, more: object = {}) => res.write('data: ' + JSON.stringify({ choices: [{ index: 0, delta, finish_reason: null }], ...more }) + '\n\n')
  const pause = () => new Promise((r) => setTimeout(r, 15))
  for (const x of 'The person wants a short explanation. I should give an example with code.'.match(/\S+\s*/g)!) { if (!open) return; out({ reasoning_content: x }); await pause() }
  for (const x of REPLY.match(/\s*\S+/g)!) { if (!open) return; out({ content: x }); await pause() }
  res.write('data: ' + JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: 'stop' }], timings: { prompt_n: 210, cache_n: 9400, predicted_n: 120, predicted_per_second: 98.4 } }) + '\n\ndata: [DONE]\n\n')
  res.end()
}

const read = async (req: IncomingMessage) => { let s = ''; for await (const c of req) s += c; return s ? JSON.parse(s) : {} }
export const mock = (): Plugin => ({
  name: 'halos-mock',
  configureServer(server) {
    const t = setInterval(step, 250)
    server.httpServer?.on('close', () => clearInterval(t))
    server.middlewares.use(async (req, res, next) => {
      const url = new URL(req.url!, 'http://x')
      if (url.pathname === '/__mock') { const b = await read(req); if (b.scene) scene(b.scene); if (b.tour) w.tour = b.tour; return res.end('{}') }
      if (url.pathname === '/v1/chat/completions') {
        await read(req)
        if (w.engine.state === 'asleep') {
          start()
          res.writeHead(200, { 'content-type': 'text/event-stream' })
          while ((w.engine.state as EngineState) !== 'running') { res.write(': waking the model\n\n'); await new Promise((f) => setTimeout(f, 500)) }
        }
        return chat(res)
      }
      if (!url.pathname.startsWith('/api/')) return next()
      res.setHeader('content-type', 'application/json')
      try {
        const body = await read(req)
        await new Promise((r) => setTimeout(r, 60))
        res.end(JSON.stringify(answer(req.method!, url.pathname.slice(4), url.searchParams, body)))
      } catch (e) {
        res.statusCode = e instanceof Fail ? e.status : 500
        res.end(JSON.stringify({ error: (e as Error).message }))
      }
    })
  },
})
