#!/usr/bin/env node
// Takes the pictures in docs/images/ui from the real pages, filled with the sample data of ui/dev/mock.ts.
// Run it again after the UI changes, and commit what it writes. Needs `npm ci` in ui/, and Playwright.
//
//   node dev/screenshots.cjs            all pictures
//   node dev/screenshots.cjs chat keys  only these
'use strict'
const { chromium } = require('playwright')
const { spawn } = require('child_process')
const fs = require('fs')
const net = require('net')
const path = require('path')

const ROOT = path.dirname(__dirname)
const OUT = path.join(ROOT, 'docs/images/ui')
const HOME = 'http://192.168.1.40' // the sample address in ui/dev/mock.ts
const VERSION = fs.readFileSync(path.join(ROOT, 'Cargo.toml'), 'utf8').match(/^version = "(.+)"/m)[1]
const WIDE = { width: 1680, height: 1000 }
const PHONE = { width: 390, height: 844 }
const QUESTION = 'What can you help me with?'
const ANSWER = `Quite a lot, and all of it stays on this machine:

- **Write and edit** emails, notes and reports
- **Explain code**, or write some for you
- **Summarize** long texts you paste in

What are you working on?`

// name, page, and what differs from a wide window in the light theme
const PICTURES = [
  { name: 'dashboard-light', page: 'dashboard' },
  { name: 'dashboard-dark', page: 'dashboard', dark: true },
  { name: 'models', page: 'models' },
  { name: 'downloads', page: 'models/downloads' },
  { name: 'engine', page: 'engines/halogen' },
  { name: 'chat', page: 'chat' },
  { name: 'keys', page: 'credentials/keys' },
  { name: 'connect', page: 'connect/claudecode' },
  { name: 'reporting', page: 'reporting' },
  { name: 'system', page: 'settings/about', over: 'dashboard' }, // Settings lie over the page you were on
  { name: 'phone', page: 'dashboard', size: PHONE },
  { name: 'phone-chat', page: 'chat', size: PHONE },
]

const freePort = () => new Promise((resolve, reject) => {
  const s = net.createServer().on('error', reject).listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)) })
})

async function serve() {
  const port = await freePort()
  const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--mode', 'mock', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: path.join(ROOT, 'ui'), stdio: ['ignore', 'ignore', 'inherit'] })
  const base = 'http://127.0.0.1:' + port
  for (let i = 0; ; i++) {
    if (await fetch(base).then((r) => r.ok, () => false)) return { base, stop: () => vite.kill() }
    if (vite.exitCode !== null || i > 100) { vite.kill(); throw new Error('The pages did not start. Did you run npm ci in ui/?') }
    await new Promise((r) => setTimeout(r, 200))
  }
}

// WebP keeps the repository small. The browser can write it, so nothing else is needed.
async function save(blank, name, png) {
  const url = await blank.evaluate(async (data) => {
    const image = new Image()
    image.src = 'data:image/png;base64,' + data
    await image.decode()
    const canvas = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height })
    canvas.getContext('2d').drawImage(image, 0, 0)
    return canvas.toDataURL('image/webp', 0.9)
  }, png.toString('base64'))
  fs.writeFileSync(path.join(OUT, name + '.webp'), Buffer.from(url.split(',')[1], 'base64'))
  console.log(name)
}

async function take(browser, base, blank, { name, page: to, over, dark = false, size = WIDE }) {
  // Each picture starts afresh, or the chats of the ones before would be listed.
  await fetch(base + '/__mock', { method: 'POST', body: JSON.stringify({ scene: 'ready' }) })
  const context = await browser.newContext({ viewport: size, deviceScaleFactor: 2, colorScheme: dark ? 'dark' : 'light', reducedMotion: 'reduce' })
  await context.addInitScript(() => localStorage.setItem('seasonal', 'off')) // the same pictures on every day of the year
  try {
    const page = await context.newPage()
    await page.route(HOME + '/**', async (route) => {
      const { pathname, search } = new URL(route.request().url())
      if (pathname === '/v1/chat/completions') {
        const part = { choices: [{ index: 0, delta: { content: ANSWER }, finish_reason: 'stop' }], timings: { prompt_n: 214, cache_n: 0, predicted_n: 162, predicted_per_second: 98.4 } }
        return route.fulfill({ contentType: 'text/event-stream', body: `data: ${JSON.stringify(part)}\n\ndata: [DONE]\n\n` })
      }
      const response = await route.fetch({ url: base + pathname + search })
      if (!pathname.startsWith('/api/')) return route.fulfill({ response })
      // The sample data has a made-up version.
      const body = (await response.text()).replaceAll('"version":"0.1.0"', `"version":"${VERSION}"`)
      return route.fulfill({ response, body })
    })
    // The conversation lives in the tab, so it stays when the page changes.
    await page.goto(HOME + '/#/chat')
    await page.getByLabel('Your message').fill(QUESTION)
    await page.getByRole('button', { name: 'Send', exact: true }).click()
    await page.locator('.msg.bot').getByText(/tokens per second/).waitFor()
    for (const hash of over ? [over, to] : [to]) await page.evaluate((h) => { location.hash = h }, '#/' + hash)
    await page.waitForTimeout(1200) // for the data and charts of the page
    if (to === 'chat' && size === WIDE) await page.locator('.pastrow').waitFor() // the list of chats is read every few seconds
    await page.evaluate(() => { document.activeElement?.blur(); scrollTo(0, 0); return document.fonts.ready })
    if (await page.getByText('The mock has no answer').count()) throw new Error(`The sample data lacks something that ${to} asks for.`)
    const png = await page.screenshot()
    await page.unrouteAll({ behavior: 'ignoreErrors' }) // the page keeps asking for news
    await save(blank, name, png)
  } finally { await context.close() }
}

async function main() {
  const names = process.argv.slice(2)
  const unknown = names.filter((n) => !PICTURES.some((p) => p.name === n))
  if (unknown.length) throw new Error(`No picture is called ${unknown.join(', ')}. There are: ${PICTURES.map((p) => p.name).join(', ')}`)
  fs.mkdirSync(OUT, { recursive: true })
  const { base, stop } = await serve()
  let browser
  try {
    browser = await chromium.launch()
    const blank = await browser.newPage()
    for (const p of PICTURES) if (!names.length || names.includes(p.name)) await take(browser, base, blank, p)
  } finally {
    await browser?.close()
    stop()
  }
}
main().catch((e) => { console.error('FAILED: ' + e.message); process.exit(1) })
