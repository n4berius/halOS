// Run by `npm test`. A shared setup is somebody else's text.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Setting } from '../src/api.ts'
import { inUse, readSetup, shareText, withSetup } from '../src/setups.ts'

const s = (key: string, kind: Setting['kind'], more: Partial<Setting> = {}) => ({ key, kind, choices: [], default: '', ...more }) as unknown as Setting
const known = [
  s('HALOGEN_CTX', 'choice', { min: 8192, max: 1048576, default: '262144', choices: [{ value: '262144', label: '262,144 tokens' }] }),
  s('HALOGEN_KV_SLOTS', 'choice', { min: 1, max: 64, default: '4' }),
  s('HALOGEN_KV8', 'toggle', { default: '0' }),
  s('HALOGEN_REASONING_EFFORT', 'choice', { choices: [{ value: 'low', label: 'Low' }] }),
  s('HALOGEN_MODEL_ID', 'text'),
]
const shareable = ['HALOGEN_CTX', 'HALOGEN_KV_SLOTS', 'HALOGEN_KV8', 'HALOGEN_REASONING_EFFORT']

test('lines from a model card are read, and only listed settings with good values pass', () => {
  const r = readSetup(`podman run -e HALOGEN_CTX=1048576 -e HALOGEN_ROPE_YARN=4 \\
    -e HALOGEN_KV_SLOTS=4 -e HALOGEN_KV8=on -e HALOGEN_MODEL_ID=evil -e HALOGEN_REASONING_EFFORT=max -v /:/host`, known, shareable)
  assert.deepEqual(r.values, { HALOGEN_CTX: '1048576', HALOGEN_KV_SLOTS: '4', HALOGEN_KV8: '1' })
  assert.deepEqual(r.ignored, ['HALOGEN_ROPE_YARN', 'HALOGEN_MODEL_ID', 'HALOGEN_REASONING_EFFORT'])
})

test('values outside their range and things that are no number are left out', () => {
  const r = readSetup('HALOGEN_CTX=9999999 HALOGEN_KV_SLOTS=1e3', known, shareable)
  assert.deepEqual(r.values, {})
  assert.equal(r.ignored.length, 2)
})

test('a value that lists several things keeps its commas', () => {
  const list = s('LLAMA_ARG_SPEC_TYPE', 'choice', { choices: [{ value: 'draft-mtp,ngram-mod', label: 'Both' }] })
  const r = readSetup('LLAMA_ARG_SPEC_TYPE=draft-mtp,ngram-mod, HALOGEN_KV8=1', [...known, list], [...shareable, 'LLAMA_ARG_SPEC_TYPE'])
  assert.deepEqual(r.values, { LLAMA_ARG_SPEC_TYPE: 'draft-mtp,ngram-mod', HALOGEN_KV8: '1' })
})

test('what halOS shares is read back, also with words around it', () => {
  const text = shareText({ engine: 'halogen', engine_version: '0.24.2', model: 'a/b', memory_gib: 128, settings: { HALOGEN_KV_SLOTS: '8' } })
  const r = readSetup('Mine:\n```\n' + text + '\n```', known, shareable)
  assert.deepEqual([r.values, r.engine, r.model], [{ HALOGEN_KV_SLOTS: '8' }, 'halogen', 'a/b'])
})

test('a setup resets what decides memory and keeps the rest', () => {
  const now = { HALOGEN_CTX: '524288', HALOGEN_REASONING_EFFORT: 'low' }
  const next = withSetup(now, { HALOGEN_KV_SLOTS: '8' }, ['HALOGEN_CTX', 'HALOGEN_KV_SLOTS'], known)
  assert.deepEqual(next, { HALOGEN_REASONING_EFFORT: 'low', HALOGEN_KV_SLOTS: '8' })
  assert.ok(inUse(next, { HALOGEN_KV_SLOTS: '8' }, ['HALOGEN_CTX', 'HALOGEN_KV_SLOTS'], known))
  assert.ok(!inUse(now, { HALOGEN_KV_SLOTS: '8' }, ['HALOGEN_CTX'], known))
  assert.deepEqual(withSetup({}, { HALOGEN_KV_SLOTS: '4' }, [], known), {})
})
