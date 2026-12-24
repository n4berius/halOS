import assert from 'node:assert/strict'
import { test } from 'node:test'
import { seasonOn } from '../src/season.ts'

const on = (y: number, m: number, d: number, zone = 'Europe/Berlin') => seasonOn(new Date(y, m - 1, d, 12), zone)

test('most days wear nothing', () => {
  let days = 0
  for (let d = new Date(2027, 0, 1, 12); d.getFullYear() === 2027; d.setDate(d.getDate() + 1)) if (seasonOn(d, 'Europe/Berlin')) days++
  assert.equal(days, 2 + 3 + 1 + 3 + 3 + 3 + 14)
  assert.equal(on(2026, 7, 15), null)
})

test('the holidays give way to the new year', () => {
  assert.equal(on(2026, 12, 17), null)
  assert.equal(on(2026, 12, 18)?.id, 'holidays')
  assert.equal(on(2026, 12, 30)?.id, 'holidays')
  assert.equal(on(2026, 12, 31)?.id, 'newyear')
  assert.equal(on(2027, 1, 2)?.id, 'newyear')
  assert.equal(on(2027, 1, 3), null)
})

test('the lunar year moves', () => {
  assert.equal(on(2027, 2, 5), null)
  assert.equal(on(2027, 2, 6)?.id, 'lunar')
  assert.equal(on(2027, 2, 8)?.id, 'lunar')
  assert.equal(on(2027, 2, 9), null)
  assert.equal(on(2028, 1, 26)?.id, 'lunar')
})

test('seasons are the other way round in the south, and nobody there gets snow in summer', () => {
  assert.equal(on(2027, 3, 20)?.id, 'spring')
  assert.equal(on(2027, 3, 20, 'Australia/Sydney')?.id, 'autumn')
  assert.equal(on(2027, 9, 22, 'America/Argentina/Buenos_Aires')?.id, 'spring')
  assert.equal(on(2026, 12, 25)?.snow, true)
  assert.equal(on(2026, 12, 25, 'Pacific/Auckland')?.snow, false)
})
