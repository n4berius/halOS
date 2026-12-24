// Run by `npm test`, which is part of `npm run build`.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { checked, isKeepCode, parts } from '../src/path.ts'

test('the address in the bar is read part by part', () => {
  assert.deepEqual(parts('#/models/downloads'), ['models', 'downloads'])
  assert.deepEqual(parts('#/engines/my%20engine'), ['engines', 'my engine'])
  assert.deepEqual(parts(''), [])
  // A part that can't be read must not stop the page.
  assert.deepEqual(parts('#/%'), ['%'])
})

test('only a code that halOS made keeps a new address', () => {
  assert.ok(isKeepCode('0123456789abcdef0123456789abcdef'))
  for (const no of ['', 'abc', '0123456789ABCDEF0123456789ABCDEF', '0123456789abcdef0123456789abcdef0', '../../0123456789abcdef0123456789abcdef',
    ...parts('#/keep/..%2F..%2Fsession').slice(1)]) assert.ok(!isKeepCode(no), no)
})

test('a request goes only where its path says', () => {
  for (const yes of ['/session', '/network/keep/0123456789abcdef0123456789abcdef', '/models/search?q=a/b&source=x', '/users/sam.lee', '/alerts/update-halos-0.0.8/dismiss', '/engines/my%20engine'])
    assert.equal(checked(yes), yes)
  for (const no of ['', 'session', '/network/keep/../../session', '/network/keep/..%2F..%2Fsession', '/network/keep/%2e%2e/x', '/a/./b', '/a//b', '/a/', '/a\\b', '/a/b%5Cc',
    '/a/%', '/a b', '/a#b', '/a/b%23c', '/a?b#c', '/a/b%3Fc', '/a/b%0Ac'])
    assert.throws(() => checked(no), Error, no)
})
