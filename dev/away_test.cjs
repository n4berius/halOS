#!/usr/bin/env node
// What a page asks a model for goes on when the page goes away: loaded again, or out of sight on a
// phone whose browser drops its connections. On the stand-ins of dev/run.sh, in a phone's browser.
//
//   node dev/away_test.cjs
//
// The page reaches halOS through a small proxy here, which can cut its connections, or hold them so
// that nothing arrives and nobody says so.
'use strict'
const { chromium } = require('playwright')
const fs = require('fs')
const net = require('net')
const os = require('os')
const path = require('path')
const { startAll } = require('./e2e.cjs')

const PASSWORD = 'correct horse battery'
const SLOW = 7 // seconds each thing takes to make
const check = (ok, what) => { if (!ok) throw new Error(what) }

async function proxy(to) {
  const open = new Set()
  let held = false
  let down = 0
  const server = net.createServer((from) => {
    if (Date.now() < down) return from.destroy()
    const on = net.connect(Number(new URL(to).port), '127.0.0.1')
    const pair = { from, on, dead: held }
    open.add(pair)
    from.on('data', (d) => { if (!pair.dead) on.write(d) })
    on.on('data', (d) => { if (!pair.dead) from.write(d) })
    const end = () => { from.destroy(); on.destroy(); open.delete(pair) }
    for (const s of [from, on]) { s.on('error', end); s.on('close', end) }
  })
  await new Promise((done) => server.listen(0, '127.0.0.1', done))
  return {
    base: 'http://127.0.0.1:' + server.address().port,
    /** Every connection is closed, and none is taken for `ms`. */
    cut(ms = 0) { down = Date.now() + ms; for (const p of open) { p.from.destroy(); p.on.destroy() } },
    /** The connections that are open now pass nothing on any more, without ending. */
    freeze() { for (const p of open) p.dead = true },
    close() { server.close(); this.cut() },
  }
}

/** The page goes out of sight, or comes back, as when a phone shows another app. */
const sight = (page, seen) => page.evaluate((seen) => {
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => !seen })
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => seen ? 'visible' : 'hidden' })
  document.dispatchEvent(new Event('visibilitychange'))
}, seen)

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-away-'))
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }))
  const own = await startAll({ FAKE_HF_RATE: '0', HALOS_DEV_DIR: path.join(dir, 'state'), FAKE_PICTURE_S: String(SLOW), FAKE_SOUND_S: String(SLOW), FAKE_MESH_S: String(SLOW), FAKE_TPS: '12' })
  const via = await proxy(own.base)
  const base = via.base
  let browser, code = 1
  const problems = []
  try {
    browser = await chromium.launch()
    const context = await browser.newContext({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true })
    const page = await context.newPage()
    page.setDefaultTimeout(60000)
    page.on('pageerror', (e) => problems.push(e.message))
    // Asked past the proxy, which the test breaks.
    const api = async (method, to, data) => {
      const r = await page.request.fetch(own.base + '/api' + to, { method, headers: { 'X-Halos': '1' }, ...(data && { data }) })
      const answer = await r.json().catch(() => ({}))
      if (!r.ok()) throw new Error(`${method} /api${to} answered ${r.status()}: ${answer.error}`)
      return answer
    }
    const until = async (what, test) => {
      for (const end = Date.now() + 90000; Date.now() < end; await page.waitForTimeout(300)) if (await test()) return
      throw new Error('Waited for ' + what)
    }
    const button = (name) => page.getByRole('button', { name, exact: typeof name === 'string' })
    const made = async (kind) => (await api('GET', '/artifacts')).items.filter((a) => a.kind === kind).length
    const making = () => api('GET', '/making')
    const nothingWaits = () => until('halOS to forget what the page has', async () => !(await making()).length)
    const quiet = async (where) => check(!(await page.getByText(/connection to halOS was lost|can’t reach halOS/i).count()), where + ': the page alarmed')

    await page.goto(base)
    await page.getByRole('heading', { name: 'Welcome to halOS' }).waitFor()
    await api('POST', '/setup', { password: PASSWORD })
    await api('POST', '/tour/done', {})
    await page.reload()
    await api('PUT', '/settings', { hf_token: 'hf_test' })

    console.log('Models: chat, pictures, sound effects and 3D')
    const repo = 'peonist-ai/halogen-qwen3.8-27b-ht4'
    await api('POST', '/models/accept', { repo })
    const info = await api('GET', '/models/repo?source=huggingface&repo=' + encodeURIComponent(repo))
    await api('POST', '/models/download', { source: 'huggingface', repo, files: info.variants[0].files })
    const idle = async () => (await api('GET', '/overview')).jobs.every((j) => j.state !== 'running')
    await until('the chat model', idle)
    const chat = (await api('GET', '/models')).installed.find((m) => m.kind === 'main').id
    const running = async () => (await api('GET', '/overview')).engines.find((e) => e.id === 'halogen').state === 'running'
    await api('POST', '/engines/halogen/use', { model: chat })
    await until('the engine', running)
    const picture = (await api('GET', '/images')).models.find((m) => m.new_pictures)
    await api('POST', '/images/' + picture.id + '/download')
    await until('the picture model', idle)
    const sound = (await api('GET', '/audio')).models.find((m) => m.makes === 'Sound effects')
    await api('POST', '/audio/' + sound.id + '/download')
    await until('the sound model', idle)

    console.log('A picture, and the page is loaded again while it is made')
    const draw = async (what) => {
      await page.goto(base + '/#/chat/pictures')
      await page.getByLabel('What should it show?').fill(what)
      await button('Make picture').click()
      await until('halOS to have it', async () => (await making()).length === 1)
    }
    await draw('A red bicycle')
    await page.reload()
    await page.getByText('Making it.').waitFor()
    await page.getByRole('img', { name: 'A red bicycle' }).waitFor()
    check(await made('picture') === 1, 'one picture is kept')
    await nothingWaits()

    console.log('The same with the connection cut while the page is out of sight')
    await draw('A yellow wall')
    await sight(page, false)
    via.cut(3000)
    await page.waitForTimeout(4000)
    await sight(page, true)
    await page.getByRole('img', { name: 'A yellow wall' }).waitFor()
    await quiet('cut off')
    check(await made('picture') === 2, 'the second is kept')
    await nothingWaits()

    console.log('A connection that died without saying so')
    await draw('A blue door')
    // A browser keeps spare connections and asks on any of them. They die too, all that it can have.
    await page.evaluate(() => Promise.all([1, 2, 3, 4, 5, 6].map(() => fetch('/api/session').then((r) => r.text()))))
    await sight(page, false)
    via.freeze()
    await page.waitForTimeout((SLOW + 2) * 1000)
    await sight(page, true)
    await page.getByRole('img', { name: 'A blue door' }).waitFor({ timeout: 10000 })
    await nothingWaits()

    console.log('Stop still stops it')
    await draw('Never wanted')
    await button('Stop').click()
    await nothingWaits()
    await page.waitForTimeout((SLOW + 2) * 1000)
    check(await made('picture') === 3, 'a stopped picture is not kept')

    console.log('A sound, made while the page is closed')
    await page.goto(base + '/#/chat/sounds')
    await page.getByLabel('What sound?').fill('Rain on a tin roof')
    await button('Make sound').click()
    await until('halOS to have it', async () => (await making()).length === 1)
    await page.goto('about:blank')
    await page.waitForTimeout((SLOW + 2) * 1000)
    check(await made('sound') === 1, 'the sound is kept with no page open')
    await page.goto(base + '/#/chat/sounds')
    await page.locator('audio[aria-label="Rain on a tin roof"]').waitFor()
    await nothingWaits()

    console.log('Text read aloud, and the page is loaded again meanwhile')
    await api('POST', '/models/accept', { repo: 'terms:Supertone/supertonic-3' })
    await api('POST', '/audio/supertonic-3/download')
    await until('the voice', idle)
    await page.goto(base + '/#/chat/speech')
    await page.getByLabel('Text', { exact: true }).fill('Good evening')
    await button('Read aloud').click()
    await until('halOS to have it', async () => (await making()).length === 1)
    await page.reload()
    await page.locator('audio[aria-label="Good evening"]').waitFor()
    await nothingWaits()

    console.log('A chat reply, and the page is loaded again while it is written')
    const reply = () => page.locator('.msg.bot').last()
    const ask = async (what) => {
      await page.getByLabel('Your message').fill(what)
      await button('Send').click()
    }
    const chats = async () => api('GET', '/chats')
    const messages = async () => (await api('GET', '/chats/' + (await chats())[0].id)).messages
    await page.goto(base + '/#/chat')
    await ask('Tell me about your day, at length.')
    await reply().locator('.md').waitFor()
    await page.reload()
    await reply().getByText(/tokens per second/).waitFor()
    await until('the reply to be saved', async () => (await messages()).length === 2)
    const first = (await messages())[1]
    check(first.text && !first.error && !first.stopped, 'the whole reply is saved: ' + JSON.stringify(first))
    await nothingWaits()

    console.log('A chat reply with the connection cut')
    await ask('And the day before?')
    await page.locator('.msg.bot').nth(1).locator('.md').waitFor()
    via.cut(2000)
    await page.locator('.msg.bot').nth(1).getByText(/tokens per second/).waitFor()
    await until('the reply to be saved', async () => (await messages()).length === 4)
    check(!(await messages())[3].error, 'no error on the reply')
    await quiet('chat')
    await nothingWaits()

    console.log('Stop still stops a reply')
    await ask('Now a very long story.')
    await page.locator('.msg.bot').nth(2).locator('.md').waitFor()
    await button('Stop').click()
    await until('the stopped reply to be saved', async () => (await messages()).length === 6)
    check((await messages())[5].stopped, 'marked as stopped')
    await nothingWaits()

    console.log('A 3D model, and the page is loaded again while it is made')
    const mesh = async () => api('GET', '/models').then((m) => m.recommended.find((x) => x.makes === '3D models' && x.name === 'Pixal3D'))
    await until('the 3D package', mesh)
    const m = await mesh()
    await api('POST', '/models/accept', { repo: 'terms:' + m.terms })
    await api('POST', '/models/download', { catalog: m.id })
    await until('the 3D download', idle)
    await api('POST', '/engines/halogen/use', { model: m.id })
    await until('the 3D model maker', running)
    await page.goto(base + '/#/chat/3d')
    const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4//8/AAX+Av4N70a4AAAAAElFTkSuQmCC', 'base64')
    await page.locator('main input[type=file]').setInputFiles({ name: 'rocking-chair.png', mimeType: 'image/png', buffer: png })
    await button('Make 3D model').click()
    await until('halOS to have it', async () => (await making()).length === 1)
    await page.reload()
    await page.getByText('Drag to turn it.').waitFor()
    check(await made('mesh') === 1, 'the 3D model is kept')
    await nothingWaits()

    check(!problems.length, 'errors on the page: ' + problems.join('; '))
    console.log('All passed')
    code = 0
  } catch (e) {
    console.error(e.message)
    for (const context of browser?.contexts() ?? []) for (const page of context.pages()) await page.screenshot({ path: path.join(os.tmpdir(), 'halos-away-failed.png') }).catch(() => {})
  } finally {
    await browser?.close()
    via.close()
    await own.stop()
    process.exit(code)
  }
}

main()
