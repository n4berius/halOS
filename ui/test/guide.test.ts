// Run by `npm test`. The tour and the help must not point at things that aren't there.
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { test } from 'node:test'
import { ARTICLES, TOUR, helpFor } from '../src/guide.ts'
import { pieces } from '../src/inline.ts'

const docs = new URL('../../docs/help/', import.meta.url)
const files = readdirSync(docs).filter((f) => f.endsWith('.md'))

test('every help file is in the list, and every listed one is there', () => {
  assert.deepEqual(files.map((f) => f.slice(0, -3)).sort(), ARTICLES.map((a) => a.id).sort())
  for (const f of files) assert.match(readFileSync(new URL(f, docs), 'utf8'), /^# \S/, f + ' starts with its title')
})

test('the links between help files go somewhere', () => {
  const users = new Set(ARTICLES.filter((a) => a.users).map((a) => a.id))
  for (const f of files) for (const [, to] of readFileSync(new URL(f, docs), 'utf8').matchAll(/\]\((?!https?:)([^)]*\.md)\)/g)) {
    assert.ok(files.includes(to), f + ' links to ' + to)
    if (users.has(f.slice(0, -3))) assert.ok(users.has(to.slice(0, -3)), `${f} is for users, ${to} is not`)
  }
})

test('pages and tour steps lead to an article, and steps point at something a page has', () => {
  const ids = ARTICLES.map((a) => a.id)
  const src = new URL('../src/', import.meta.url)
  const code = readdirSync(src, { recursive: true, encoding: 'utf8' }).filter((f) => f.endsWith('.tsx')).map((f) => readFileSync(new URL(f, src), 'utf8')).join('\n')
  for (const s of TOUR) {
    assert.ok(ids.includes(s.help), s.id + ': ' + s.help)
    assert.ok(code.includes(`data-tour="${s.target}"`), s.id + ': no page has data-tour="' + s.target + '"')
  }
  for (const route of [['dashboard'], ['chat'], ['system'], ['system', 'updates'], ['engines', 'halogen'], ['credentials'], ['logs'], ['selftest'], ['nowhere'], []]) assert.ok(ids.includes(helpFor(route)), route.join('/'))
  assert.equal(helpFor(['chat', 'sounds']), 'sounds')
  assert.equal(helpFor(['logs']), 'problems')
  assert.equal(helpFor(['selftest']), 'monitoring')
})

test('only the help turns a file name into a link', () => {
  const text = 'See [Updates](updates.md) and **[more](https://example.org)**.'
  assert.deepEqual(pieces(text, true)[1], { kind: 'link', text: 'Updates', to: '#/help/updates' })
  assert.ok(!pieces(text).some((p) => typeof p !== 'string' && p.kind === 'link' && p.to.startsWith('#')))
})
