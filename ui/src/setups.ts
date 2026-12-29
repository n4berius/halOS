// Ready-made setups: choosing one, telling which one is in use, and reading one that somebody shared.
// A shared setup is somebody else's text, so only listed settings with checked values get through.
import type { Config, Setting } from './api'

export type Values = Record<string, string>

/** The draft after choosing a setup. Sizing settings it leaves out go back to the recommended value,
 *  and so does what the setup in use before had set. */
export function withSetup(now: Values, setup: Values, reset: string[], known: Setting[]): Values {
  const out = { ...now }
  for (const k of reset) delete out[k]
  for (const [k, v] of Object.entries(setup)) {
    if (v === known.find((s) => s.key === k)?.default) delete out[k]
    else out[k] = v
  }
  return out
}

/** Whether two forms hold the same settings. A value that is the default counts as not set. */
export function sameSettings(a: Config, b: Config, known: Setting[]): boolean {
  const flat = (c: Config) => JSON.stringify([
    Object.entries(c.values).filter(([k, v]) => v !== known.find((s) => s.key === k)?.default).sort(),
    Object.entries(c.extra).sort(),
    c.mode,
    [...c.npu_models].sort(),
  ])
  return flat(a) === flat(b)
}

export const inUse = (now: Values, setup: Values, sizing: string[], known: Setting[]) =>
  Object.entries(setup).every(([k, v]) => (now[k] ?? known.find((s) => s.key === k)?.default) === v)
  && sizing.every((k) => k in setup || now[k] === undefined)

function checked(s: Setting, v: string): string | null {
  if (s.kind === 'toggle') return v === '1' || v === 'on' ? '1' : v === '0' || v === 'off' ? '0' : null
  if (s.choices.some((c) => c.value === v)) return v
  if (s.min === undefined && s.max === undefined) return null
  const n = Number(v)
  return /^\d+(\.\d+)?$/.test(v) && (s.min === undefined || n >= s.min) && (s.max === undefined || n <= s.max) ? v : null
}

export interface Read { values: Values; ignored: string[]; engine: string; model: string }

/** Takes what halOS shares, and also lines such as NAME=value from a model card or a command. */
export function readSetup(text: string, known: Setting[], shareable: string[]): Read {
  let pairs: [string, string][] = []
  let engine = '', model = ''
  const json = text.slice(text.indexOf('{'), text.lastIndexOf('}') + 1)
  let shared: { settings?: unknown; engine?: unknown; model?: unknown } | null = null
  try { shared = JSON.parse(json) } catch { /* lines, then */ }
  if (shared && typeof shared.settings === 'object' && shared.settings) {
    pairs = Object.entries(shared.settings).map(([k, v]) => [k, String(v)])
    engine = typeof shared.engine === 'string' ? shared.engine : ''
    model = typeof shared.model === 'string' ? shared.model : ''
  } else {
    pairs = [...text.matchAll(/\b([A-Z][A-Z0-9_]+)[=:][ \t]*["']?((?:[^\s"',\\]|,(?=[a-z]))+)/g)].map((m) => [m[1], m[2]])
  }
  const values: Values = {}
  const ignored: string[] = []
  for (const [k, v] of pairs) {
    const s = shareable.includes(k) ? known.find((x) => x.key === k) : undefined
    const good = s ? checked(s, v) : null
    if (good === null) ignored.push(k)
    else values[k] = good
  }
  return { values, ignored: [...new Set(ignored)], engine, model }
}

export const shareText = (p: { engine: string; engine_version: string; model: string; memory_gib: number; settings: Values }) =>
  JSON.stringify({ halos_setup: 1, ...p }, null, 2)
