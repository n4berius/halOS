import assert from 'node:assert/strict'
import { test } from 'node:test'
import { pieceEnd, spokenWords } from '../src/voice-session.ts'

/** What is read of a reply that arrives a few letters at a time. */
function read(reply: string, step = 3) {
  const said: string[] = []
  let from = 0
  for (let got = step; got - step < reply.length; got += step) {
    const all = reply.slice(0, got), done = got >= reply.length
    for (let end = pieceEnd(all, from, done); end; end = pieceEnd(all, from, done)) {
      const words = spokenWords(all.slice(from, end))
      from = end
      if (words) said.push(words)
    }
  }
  return said
}

test('a reply is read a sentence at a time, as it is written', () => {
  assert.deepEqual(read('Sure. A tomato pasta takes twenty minutes. Do you have spaghetti?'),
    ['Sure. A tomato pasta takes twenty minutes.', 'Do you have spaghetti?'])
  // Not cut at the dot of a number, and the first sentence doesn't wait for the rest.
  assert.equal(pieceEnd('It costs 3.50 in all, which', 0, false), 0)
  assert.equal(pieceEnd('This one is whole. And', 0, false), 18)
  assert.deepEqual(read('Yes'), ['Yes'])
})

test('marks for the eyes are not said, and code is not read out', () => {
  assert.equal(spokenWords('**Bold** and `code` with a [link](http://example.com).'), 'Bold and code with a link.')
  assert.equal(spokenWords('- one\n- two_words'), 'one two_words')
  assert.deepEqual(read('Here is how to do it:\n```\nls. rm -rf x. echo done. \n```\nThat is all there is.'),
    ['Here is how to do it:', 'I put the code in the chat.', 'That is all there is.'])
})
