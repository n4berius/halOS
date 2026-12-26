import assert from 'node:assert/strict'
import test from 'node:test'
import { clock, content, frameTimes, kindOf, room } from '../src/attach.ts'

test('a video gives a picture a second, from 4 to 24, spread over it', () => {
  assert.deepEqual(frameTimes(2), [0.25, 0.75, 1.25, 1.75])
  assert.equal(frameTimes(10).length, 10)
  const long = frameTimes(3600)
  assert.equal(long.length, 24)
  assert.ok(long[0] > 0 && long[23] < 3600)
  assert.equal(frameTimes(60, 6).length, 6)
  assert.equal(clock(65.4), '1:05')
  assert.equal(clock(3725), '1:02:05')
})

test('a file is known by its type or its name', () => {
  assert.equal(kindOf({ name: 'a.PDF', type: '' }), 'pdf')
  assert.equal(kindOf({ name: 'a.mov', type: 'video/quicktime' }), 'video')
  assert.equal(kindOf({ name: 'a.jpg', type: 'image/jpeg' }), 'picture')
  assert.equal(kindOf({ name: 'notes.md', type: '' }), 'text')
  assert.equal(kindOf({ name: 'a.docx', type: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document' }), null)
})

test('a file may take what the context has left', () => {
  assert.equal(room(65536, 1000), 65536 - 1000 - 4096)
  assert.equal(room(4096, 4000), 0)
  assert.equal(room(null, 0), 150_000)
})

test('a message is sent as text where it has no picture, and without pictures to a model that reads none', () => {
  assert.equal(content({ text: 'Hi' }, false), 'Hi')
  const file = { name: 'a.pdf', kind: 'pdf' as const, about: '2 pages', parts: [{ text: 'Page 1' }, { image: 'data:x' }] }
  assert.deepEqual(content({ text: 'What?', files: [file] }, true), [{ type: 'text', text: 'Page 1' }, { type: 'image_url', image_url: { url: 'data:x' } }, { type: 'text', text: 'What?' }])
  const blind = content({ text: 'What?', files: [file] }, false)
  assert.equal(typeof blind, 'string')
  assert.match(blind as string, /left out[\s\S]*What\?$/)
})
