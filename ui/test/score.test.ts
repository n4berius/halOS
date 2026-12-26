// Run by `npm test`.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { margin, took } from '../src/score.ts'

test('a margin shrinks with more questions and never vanishes', () => {
  assert.equal(margin(50, 100), 10)
  assert.equal(margin(15, 30), 17)
  assert.ok(margin(100, 100) > 0)
  assert.equal(margin(0, 0), 100)
})

test('times are said roughly', () => {
  assert.equal(took(20), '1 min')
  assert.equal(took(2400), '40 min')
  assert.equal(took(9000), '2 h 30 min')
  assert.equal(took(5 * 86400), '5 days')
})
