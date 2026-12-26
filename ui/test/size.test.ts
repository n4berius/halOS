// Run by `npm test`. The page refuses what halosd would.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { sizeProblem } from '../src/size.ts'

test('a custom picture size', () => {
  for (const [w, h] of [['256', '256'], ['1536', '1024'], ['2048', '768'], [' 832 ', '1216']]) assert.equal(sizeProblem(w, h), '', `${w}x${h}`)
  for (const [w, h] of [['', '512'], ['240', '512'], ['2064', '512'], ['512.5', '512'], ['1552', '1024'], ['2048', '2048']]) assert.ok(sizeProblem(w, h), `${w}x${h}`)
  assert.match(sizeProblem('1000', '512'), /Try 1008 instead of 1000/)
})
