#!/usr/bin/env node
// Tries how the chat reads the marks in a line (ui/src/inline.ts), also in lines that are very long.
// Needs the UI's packages: npm ci in ui/ first.
//
//   node dev/markdown_test.mjs
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const ui = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'ui')
const out = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-markdown-'))
process.on('exit', () => fs.rmSync(out, { recursive: true, force: true }))
// Vite turns the TypeScript into what Node reads, as it does for the page.
const { build } = await import(pathToFileURL(path.join(ui, 'node_modules/vite/dist/node/index.js')))
await build({ root: ui, configFile: false, logLevel: 'error', build: { ssr: 'src/inline.ts', outDir: out, emptyOutDir: true, minify: false } })
const { pieces, LONGEST } = await import(pathToFileURL(path.join(out, 'inline.js')))

let failed = 0
const check = (ok, what) => { console.log(`${ok ? 'ok   ' : 'FAIL '} ${what}`); if (!ok) failed = 1 }
const same = (text, want, what) => check(JSON.stringify(pieces(text)) === JSON.stringify(want), `${what}: ${JSON.stringify(pieces(text))}`)

same('plain words', ['plain words'], 'words stay as they are')
same('a `b*c*` d', ['a ', { kind: 'code', text: 'b*c*' }, ' d'], 'code keeps its stars')
same('**bold *and* more**', [{ kind: 'bold', inside: ['bold ', { kind: 'italic', inside: ['and'] }, ' more'] }], 'italic inside bold')
same('2 * 3 * 4', ['2 * 3 * 4'], 'stars with spaces are stars')
same('[halOS](https://example.org/a) x', [{ kind: 'link', text: 'halOS', to: 'https://example.org/a' }, ' x'], 'a link')
same('[no](javascript:alert(1))', ['[no](javascript:alert(1))'], 'only links to the web become links')
same('**open', ['**open'], 'a mark that never closes is text')

// A model can write one endless line. The page reads the reply again every 40 ms while it grows.
for (const [name, line] of [['brackets', '['.repeat(320000)], ['stars', '**' + 'a '.repeat(160000)], ['both', '[a](**b '.repeat(40000)]]) {
  const from = performance.now()
  const got = pieces(line)
  const ms = Math.round(performance.now() - from)
  check(got.length === 1 && got[0] === line, `a line of ${line.length} ${name} is shown as it is`)
  check(ms < 200, `and that took ${ms} ms`)
}
for (const [name, part] of [['brackets', '['], ['bold', '**a '], ['links', '[a](b '], ['code', '`a']]) {
  const most = part.repeat(LONGEST / part.length)
  pieces(most)
  const from = performance.now()
  for (let i = 0; i < 5; i++) pieces(most)
  const ms = (performance.now() - from) / 5
  check(ms < 100, `the longest line that is read for marks, all ${name}, takes ${ms.toFixed(1)} ms`)
}
same('`a`' + ' '.repeat(LONGEST), ['`a`' + ' '.repeat(LONGEST)], 'one character more than that, and the marks stay')
process.exit(failed)
