#!/usr/bin/env node
// Walks the first-preview path in a real browser, on top of dev/run.sh and its stand-ins.
//
//   node dev/e2e.cjs            starts dev/run.sh on free ports, tests, stops it
//
//   E2E_BASE=http://127.0.0.1:8080   use a fresh halOS that already runs (no password set yet)
//   E2E_HF=http://127.0.0.1:18090    its Hugging Face stand-in, to slow the download down and speed it up
//   E2E_MOCK=1                       it is the UI's own mock (npm run dev:mock): leave out what the mock doesn't do
//   E2E_MODEL="Qwen3.8-27B"          the recommended model to download (default: the best match)
//   E2E_SHOTS=DIR                    a picture after every step (default: only when a step fails, in /tmp/halos-e2e)
//   E2E_HEADED=1                     show the browser
'use strict'
const { chromium } = require('playwright')
const { execFileSync, spawn } = require('child_process')
const fs = require('fs')
const net = require('net')
const os = require('os')
const path = require('path')

const PASSWORD = 'correct horse battery'
const USER = { name: 'sam', password: 'sams long password' }
const SETTING = 'HALOGEN_KV_SLOTS' // the setting that is changed
const SHOTS = process.env.E2E_SHOTS || '/tmp/halos-e2e'
const MOCK = process.env.E2E_MOCK === '1'

// ---- Every selector, in one place. p is the page. -------------------------------------------------
const button = (p, name) => p.getByRole('button', { name, exact: typeof name === 'string' })
const dialog = (p) => p.locator('dialog[open]:not(.settings)') // the settings window holds other dialogs
const at = {
  // First run and sign-in
  welcome: (p) => p.getByRole('heading', { name: 'Welcome to halOS' }),
  signInTitle: (p) => p.getByRole('heading', { name: 'Sign in' }),
  name: (p) => p.getByLabel('Name', { exact: true }),
  password: (p) => p.getByLabel(/^Password(?! again)/),
  passwordAgain: (p) => p.getByLabel('Password again'),
  finishSetup: (p) => button(p, 'Save and continue'),
  signIn: (p) => button(p, 'Sign in'),
  account: (p) => button(p, 'Account'),
  signOut: (p) => button(p, 'Sign out'),
  // Frame
  nav: (p, name) => p.getByRole('navigation', { name: 'Main' }).getByRole('link', { name, exact: typeof name === 'string' }),
  navAll: (p) => p.getByRole('navigation', { name: 'Main' }).locator('.scroller a.item'), // the pages of the side that is open
  title: (p, name) => p.getByRole('heading', { level: 1, name, exact: true }),
  tab: (p, name) => p.locator('nav.tabs').getByRole('link', { name }),
  section: (p, name) => p.getByRole('navigation', { name: 'Main' }).getByRole('link', { name, exact: true }), // under Chat, in the sidebar
  setting_: (p, name) => p.getByRole('navigation', { name: 'Settings sections' }).getByRole('link', { name, exact: true }),
  // Models: a card is a section with the model's name as its heading
  card: (p, name) => p.locator('section').filter({ has: p.getByRole('heading', { level: 2, name, exact: true }) }),
  // A row of the list under Get models.
  row: (p, name) => p.locator('.mitem').filter({ has: p.getByRole('heading', { level: 3, name, exact: true }) }),
  bestRow: (p) => p.locator('.mitem').filter({ hasText: 'Best match' }).filter({ has: p.getByRole('button', { name: /^Download/ }) }),
  rowName: (row) => row.getByRole('heading', { level: 3 }),
  download: (card) => card.getByRole('button', { name: /^Download/ }),
  pause: (card) => card.getByRole('button', { name: 'Pause' }),
  resume: (card) => card.getByRole('button', { name: 'Resume' }),
  progress: (card) => card.getByRole('progressbar'),
  finished: (card) => card.getByText('Finished', { exact: true }),
  useModel: (card) => card.getByRole('button', { name: /^Use/ }),
  // Engine
  engineState: (p, state) => p.locator('main .ch').getByText(state, { exact: true }).first(),
  engineLink: (p) => p.locator('a[href^="#/engines/"], button').filter({ hasText: /^(Settings|Open settings|Tune.*)$/ }).first(),
  setting: (p, key) => p.locator('.set').filter({ hasText: key }),
  settingInput: (row) => row.locator('select, input').first(),
  apply: (p) => button(p, 'Restart and apply'),
  unsaved: (p) => p.getByRole('region', { name: 'Unsaved changes' }),
  command: (p) => p.locator('section').filter({ has: p.getByRole('heading', { name: 'The container halOS runs' }) }).locator('pre'),
  // Chat
  message: (p) => p.getByLabel('Your message'),
  send: (p) => button(p, 'Send'),
  newChat: (p) => p.locator('[aria-label="New chat"]:visible, a.item.new:visible'),
  replies: (p) => p.locator('.msg.bot'),
  reply: (p) => p.locator('.msg.bot').last(),
  replyDone: (p) => p.locator('.msg.bot').last().getByText(/tokens per second/),
  // Credentials
  createKey: (p) => button(p, 'Create an API key'),
  dialogName: (p) => dialog(p).getByLabel('Name', { exact: true }),
  dialogPassword: (p) => dialog(p).getByLabel(/^Password/),
  dialogOk: (p, name) => dialog(p).getByRole('button', { name, exact: true }),
  secret: (p) => dialog(p).locator('code'),
  secretDone: (p) => dialog(p).getByRole('button', { name: 'I saved it' }),
  row: (p, name) => p.getByRole('row').filter({ has: p.getByRole('rowheader', { name, exact: true }) }),
  revoke: (row) => row.getByRole('button', { name: /^Revoke/ }),
  addUser: (p) => button(p, 'Add a user'),
}

// The sidebar shows Chat's pages or the server's, so change over first where the page is on the other side.
async function menu(p, name) {
  const link = at.nav(p, name)
  if (!await link.count()) await at.nav(p, /^(Server|Account)$/).click()
  await link.click()
}

// ---- Small helpers ----
const check = (ok, message) => { if (!ok) throw new Error(message) }
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
async function until(what, seconds, test) {
  const end = Date.now() + seconds * 1000
  for (;;) {
    const v = await test()
    if (v) return v
    if (Date.now() > end) throw new Error(`Waited ${seconds} s for ${what}`)
    await sleep(200)
  }
}
const visible = (locator, seconds = 10) => locator.waitFor({ state: 'visible', timeout: seconds * 1000 })
const freePort = () => new Promise((resolve, reject) => {
  const s = net.createServer().on('error', reject).listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)) })
})

async function startAll(more = {}) {
  const [port, hf] = [await freePort(), await freePort()]
  const lines = []
  const p = spawn(path.join(__dirname, 'run.sh'), { env: { FAKE_LOAD_S: '4', FAKE_PULL_S: '2', FAKE_SOUND_S: '5', ...process.env, ...more, HALOS_LISTEN: '127.0.0.1:' + port, FAKE_HF_PORT: String(hf), FAKE_HF_RATE: '5000000' } })
  await new Promise((resolve, reject) => {
    const read = (d) => { lines.push(String(d)); if (lines.join('').includes('run.sh: ready at ')) resolve() }
    p.stdout.on('data', read)
    p.stderr.on('data', read)
    p.on('exit', (code) => reject(new Error(`run.sh stopped (${code}):\n` + lines.join('').slice(-4000))))
  })
  // halOS answers only on this computer, at one address. The step that changes the address opens the page at
  // 127.0.0.2, so what arrives there is passed on.
  const other = net.createServer((from) => {
    const to = net.connect(port, '127.0.0.1')
    const end = () => { from.destroy(); to.destroy() }
    from.on('error', end).on('close', end).pipe(to).on('error', end).on('close', end).pipe(from)
  }).on('error', (e) => console.error('Nothing listens at 127.0.0.2: ' + e.message)).listen(port, '127.0.0.2')
  other.unref()
  const stop = () => new Promise((resolve) => { other.close(); if (p.exitCode !== null) return resolve(); p.on('exit', resolve); p.kill('SIGTERM'); setTimeout(() => { p.kill('SIGKILL'); resolve() }, 30000).unref() })
  return { base: 'http://127.0.0.1:' + port, hf: 'http://127.0.0.1:' + hf, stop, log: () => lines.join('').slice(-4000) }
}

// A pretend NAS with a few models. See dev/bin/mount.
function nas() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-nas-'))
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }))
  execFileSync('python3', ['-c', 'import sys; sys.path.insert(0, sys.argv[1]); import shares_test; shares_test.fill(sys.argv[2])', __dirname, path.join(dir, 'nas')], { env: { ...process.env, PYTHONDONTWRITEBYTECODE: '1' } })
  return dir
}

async function main() {
  let own = process.env.E2E_BASE ? null : await startAll({ FAKE_SHARES: nas() })
  const base = process.env.E2E_BASE || own.base
  const hf = process.env.E2E_HF || own?.hf
  const speed = async (rate) => { if (hf) await fetch(hf + '/_fake', { method: 'POST', body: JSON.stringify({ rate }) }) }
  let browser, page, n = 0, code = 1
  const problems = []
  const watch = (p) => {
    p.on('pageerror', (e) => problems.push('page error: ' + e.message))
    p.on('console', (m) => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) problems.push('console: ' + m.text()) })
  }
  const shot = async (name) => { fs.mkdirSync(SHOTS, { recursive: true }); const f = path.join(SHOTS, name + '.png'); await page.screenshot({ path: f, fullPage: true }).catch(() => {}); return f }
  const step = async (name, run) => {
    console.log(String(++n).padStart(3) + '. ' + name)
    await run()
    if (process.env.E2E_SHOTS) await shot(String(n).padStart(2, '0') + '-' + name.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, 50))
  }
  // A program that talks to /v1, with a key or without. It is not the browser, so it has no cookie.
  const program = async (key) => {
    const r = await fetch(base + '/v1/chat/completions', { method: 'POST', headers: { 'content-type': 'application/json', ...(key && { authorization: 'Bearer ' + key }) }, body: JSON.stringify({ messages: [{ role: 'user', content: 'Hi from an app' }], max_tokens: 200 }) })
    return { status: r.status, body: await r.json().catch(() => ({})) }
  }

  try {
    browser = await chromium.launch({ headless: process.env.E2E_HEADED !== '1' })
    page = await browser.newPage({ viewport: { width: 1280, height: 900 } })
    page.setDefaultTimeout(10000)
    watch(page)
    let model = process.env.E2E_MODEL, secret

    await step('An address the page can\'t read doesn\'t leave the window empty', async () => {
      await page.goto(base + '/#/%E0')
      await until('something to read', 10, async () => (await page.locator('body').innerText()).trim().length > 20)
      problems.length = 0 // the page may say in the console what it couldn't read
    })

    await step('Set the halos_admin password', async () => {
      await page.goto(base)
      await visible(at.welcome(page), 15)
      await at.password(page).fill(PASSWORD)
      await at.passwordAgain(page).fill(PASSWORD)
      await at.finishSetup(page).click()
      await visible(at.title(page, 'Overview'))
      // The tour starts now. dev/tour_test.cjs goes through it.
      await button(page, 'Skip the tour').click()
    })

    await step('Download a recommended model and see progress', async () => {
      await speed(5000000)
      await menu(page, 'Models')
      await visible(at.title(page, 'Models'))
      const row = model ? at.row(page, model) : at.bestRow(page)
      await visible(row)
      model = (await at.rowName(row).innerText()).trim()
      console.log('     ' + model)
      await at.download(row).click()
      const job = at.card(page, model)
      await visible(at.progress(job))
      const now = async () => Number(await at.progress(job).getAttribute('aria-valuenow'))
      const first = await now()
      await until('the progress to move', 15, async () => await now() > first)
    })

    await step('Pause and resume it', async () => {
      const job = at.card(page, model)
      const now = async () => Number(await at.progress(job).getAttribute('aria-valuenow'))
      await at.pause(job).click()
      await visible(at.resume(job))
      await sleep(2500) // one round of the page's own updates, so a late one can't count as movement
      const before = await now()
      check(before < 100, 'The download finished before it could be paused. Slow it down with E2E_HF or FAKE_HF_RATE.')
      await sleep(2500)
      check(await now() === before, `A paused download still moves: ${before}%, then ${await now()}%`)
      await speed(0)
      await at.resume(job).click()
      await visible(at.finished(job), 120)
    })

    await step('Use it and wait for Running', async () => {
      await at.useModel(at.card(page, model)).click()
      await visible(at.engineState(page, /^(Installing|Starting)$/))
      await visible(at.engineState(page, 'Running'), 90)
    })

    const chat = async (text) => {
      const menu = button(page, 'Menu')
      if (await menu.isVisible()) await menu.click()
      await at.nav(page, 'Chat').click()
      await at.message(page).fill(text)
      const before = await at.replies(page).count() // an earlier reply in the same chat is already done
      await at.send(page).click()
      await until('the new reply', 10, async () => await at.replies(page).count() > before)
      // Streamed: the reply must be seen growing before it is done.
      const sizes = new Set()
      await until('the reply', 60, async () => { sizes.add((await at.reply(page).innerText().catch(() => '')).length); return await at.replyDone(page).isVisible() })
      check(sizes.size > 3, 'The reply came in one piece: it is not streamed')
      return at.reply(page).innerText()
    }
    await step('Chat, and see the answer stream in', async () => {
      const reply = await chat('Hello there')
      check(reply.length > 40, 'The reply is too short: ' + reply)
    })

    await step('Music & sounds is a section of Chat, and its old address still opens it', async () => {
      await at.nav(page, 'Server').click()
      await visible(at.nav(page, 'Models'))
      check(await at.section(page, 'Music & sounds').count() === 0, 'Music & sounds is still in the server menu')
      await at.nav(page, 'Chat').click()
      await at.section(page, 'Music & sounds').click()
      await visible(page.getByRole('heading', { name: /^(Models that make audio|Not possible yet)$/ }))
      await at.nav(page, 'Chat').click()
      await visible(at.message(page))
      await page.evaluate(() => { location.hash = '#/sounds' })
      await visible(page.getByRole('heading', { name: /^(Models that make audio|Not possible yet)$/ }))
      check(await at.section(page, 'Music & sounds').getAttribute('aria-current') === 'page', 'The section is not marked as open')
      await at.nav(page, 'Chat').click()
      await visible(at.replies(page).first()) // the conversation is still there
    })

    await step('Download the models that make audio, and make a sound beside the chat model', async () => {
      await at.nav(page, 'Chat').click()
      await at.section(page, 'Music & sounds').click()
      await page.getByRole('button', { name: 'Download ACE Music V1 Flash' }).click()
      await page.getByRole('checkbox', { name: /accept them/ }).check()
      await page.getByRole('button', { name: /Accept and download/ }).click()
      await page.getByRole('button', { name: 'Download MOSS SoundEffect v2.0' }).click()
      await visible(page.getByRole('button', { name: 'Delete MOSS SoundEffect v2.0' }), 60)
      await visible(page.getByRole('heading', { name: 'Make music' }), 60)
      await page.getByRole('combobox', { name: 'What to make' }).selectOption({ label: 'Sound effects' })
      await page.getByRole('textbox', { name: 'What sound?' }).fill('Rain on a tin roof')
      await page.getByRole('button', { name: 'Make sound' }).click()
      await visible(page.getByRole('progressbar', { name: 'Making the sound' }))
      await visible(page.getByText(/left\.$|^Almost done/))
      await shot('sound-progress')
      await visible(page.getByRole('link', { name: 'Save' }), 60)
      await shot('sounds')
      // The chat model is still the one that answers.
      await at.nav(page, 'Chat').click()
      check(await at.message(page).isEnabled(), 'Chat stopped working')
      await at.section(page, 'Music & sounds').click()
      for (const name of ['ACE Music V1 Flash', 'MOSS SoundEffect v2.0']) {
        await page.getByRole('button', { name: 'Delete ' + name }).click()
        await at.dialogOk(page, 'Delete').click()
        await visible(page.getByRole('button', { name: 'Download ' + name }))
      }
      await at.nav(page, 'Chat').click()
    })

    // What the chat says about its tokens: context, speed, in, out.
    // They open from the ring under the message box.
    const inUse = async (read) => {
      await button(page, 'Context and speed').click()
      await visible(page.locator('.use dl'))
      const got = await read(page.locator('.use dl'))
      await until('the numbers to close', 5, async () => {
        await page.keyboard.press('Escape') // the listener is added just after they open
        return await page.locator('.use').count() === 0
      })
      return got
    }
    const stat = async (dl, name) => Number((await dl.locator(':scope > div').filter({ hasText: name }).locator('dd').innerText()).split(' ')[0].replaceAll(',', ''))
    const number = (name) => inUse((dl) => stat(dl, name))
    const counts = () => inUse(async (dl) => {
      const text = await dl.innerText()
      check(await stat(dl, 'Tokens in') && await stat(dl, 'Tokens out'), 'The numbers of the chat are missing: ' + text)
      return text
    })

    if (!MOCK) await step('Download a picture model, make a picture beside the chat model, and change it', async () => {
      await at.nav(page, 'Chat').click()
      await at.section(page, 'Pictures').click()
      await page.getByRole('button', { name: 'Download FLUX.2 klein 4B' }).click()
      const prompt = page.getByLabel('What should it show?')
      await prompt.waitFor({ timeout: 90000 })
      await prompt.fill('A red bicycle')
      await page.getByRole('button', { name: 'Make picture' }).click()
      const pictures = page.locator('.gallery img')
      await until('the picture', 60, async () => await pictures.count() === 1)
      // A size of your own: refused while it doesn't fit, made once it does.
      await page.getByLabel('Shape').selectOption('custom')
      await page.getByLabel('Width').fill('1000')
      check(await page.getByRole('button', { name: 'Make picture' }).isDisabled(), 'a width that does not fit can be sent')
      await page.getByLabel('Width').fill('832')
      await page.getByLabel('Height').fill('1216')
      await page.getByRole('button', { name: 'Make picture' }).click()
      await until('the picture of that size', 60, async () => await pictures.count() === 2)
      check(await pictures.first().evaluate((i) => i.naturalWidth + 'x' + i.naturalHeight) === '832x1216', 'the size asked for')
      await page.getByRole('button', { name: 'Change', exact: true }).first().click()
      await page.getByLabel('What should change?').fill('Make it blue')
      await page.getByRole('button', { name: 'Change it' }).click()
      await until('the changed picture', 60, async () => await pictures.count() === 3)
      check(await page.locator('p.err[role=alert]').count() === 0, 'an error is shown')
      // Deleted again: a user would see the section while the model is here.
      await page.getByRole('button', { name: 'Delete FLUX.2 klein 4B' }).click()
      await at.dialogOk(page, 'Delete').click()
      await visible(page.getByRole('button', { name: 'Download FLUX.2 klein 4B' }))
      // One that only changes pictures asks for the picture first.
      await page.getByRole('button', { name: 'Download Qwen-Image-Edit 2511' }).click()
      const source = page.getByLabel('The picture to change')
      await source.waitFor({ timeout: 90000 })
      await page.getByLabel('What should change?').fill('Make it green')
      const change = page.getByRole('button', { name: 'Change it' })
      check(await change.isDisabled(), 'it can be sent without a picture')
      const had = await pictures.count()
      await source.setInputFiles({ name: 'a.png', mimeType: 'image/png', buffer: await page.screenshot() })
      await change.click()
      await until('the picture changed by it', 60, async () => await pictures.count() === had + 1)
      await page.getByRole('button', { name: 'Delete Qwen-Image-Edit 2511' }).click()
      await at.dialogOk(page, 'Delete').click()
      await visible(page.getByRole('button', { name: 'Download Qwen-Image-Edit 2511' }))
      await at.nav(page, 'Chat').click()
      await visible(at.replies(page).first())
    })

    await step('Reload: the chat is among the past ones, and goes on', async () => {
      await page.reload()
      await visible(at.message(page))
      check(await at.replies(page).count() === 0, 'A reload starts a new chat')
      await at.section(page, 'Hello there').click()
      await visible(at.reply(page))
      await counts()
      const [read, wrote] = [await number('Tokens in'), await number('Tokens out')]
      await chat('And again')
      await counts()
      check(await number('Tokens in') > read && await number('Tokens out') > wrote, 'The numbers must grow with the chat')
      check(await number('Context used') < await number('Tokens in') + await number('Tokens out'), 'The context holds each message once')
      await visible(at.section(page, 'Hello there').first())
      check(await at.section(page, 'Hello there').count() === 1, 'The chat that went on is there once')
      await button(page, 'Delete Hello there').click()
      await at.dialogOk(page, 'Delete').click()
      await visible(page.getByText('Your chats show here.'))
    })

    if (!MOCK) await step('A reply that breaks off is ended at the engine too, and a chat that can\'t be saved says why', async () => {
      // An engine that writes a few words, then an error, and never closes the connection.
      await page.evaluate(() => {
        const real = window.fetch
        window.fetch = (url, how) => {
          if (!String(url).startsWith('/v1/')) return real(url, how)
          window.ended = false
          how.signal.addEventListener('abort', () => { window.ended = true })
          const line = (d) => new TextEncoder().encode('data: ' + JSON.stringify(d) + '\n\n')
          return Promise.resolve(new Response(new ReadableStream({ start(c) { c.enqueue(line({ choices: [{ delta: { content: 'Half a' } }] })); c.enqueue(line({ error: { message: 'The engine ran out of memory.' } })) } })))
        }
      })
      const refuse = (r) => r.request().method() === 'PUT' ? r.fulfill({ status: 400, contentType: 'application/json', body: '{"error":"That is too much to send at once."}' }) : r.continue()
      await page.route('**/api/chats/*', refuse)
      await at.message(page).fill('Break off')
      await at.send(page).click()
      await visible(at.reply(page).getByText('The engine ran out of memory.'))
      await until('the page to end the reply at the engine', 5, () => page.evaluate(() => window.ended))
      await visible(page.getByRole('alert').filter({ hasText: 'This chat isn’t saved. That is too much to send at once.' }))
      await page.unroute('**/api/chats/*', refuse)
      await page.reload() // the real engine again
      await visible(at.message(page))
    })

    await step('On a phone: the message box stays above the keyboard, and only the messages scroll', async () => {
      const size = page.viewportSize()
      await page.setViewportSize({ width: 360, height: 740 })
      await chat('Hello from a phone')
      await page.setViewportSize({ width: 360, height: 400 }) // what a keyboard leaves
      await until('the box to be in sight', 5, () => page.evaluate(() => {
        const box = document.querySelector('.ask form').getBoundingClientRect(), list = document.querySelector('.msgs')
        const root = document.documentElement
        return box.bottom <= innerHeight && root.scrollHeight <= innerHeight && root.scrollWidth <= innerWidth && list.clientHeight > 100 && list.scrollHeight - list.scrollTop - list.clientHeight < 5
      }))
      await page.setViewportSize(size)
      await at.newChat(page).click()
    })

    // Makes real files in the browser: a PDF with text, one that is only a picture, and a short video.
    const madePdf = async (html) => {
      const other = await page.context().browser().newPage()
      await other.setContent(html)
      const buffer = await other.pdf()
      await other.close()
      return buffer
    }
    const attach = (name, mimeType, buffer) => page.getByLabel('Files to attach').setInputFiles({ name, mimeType, buffer })
    /** What the page sends to the engine with the next message. */
    const sends = async (text) => {
      const request = page.waitForRequest((r) => r.url().endsWith('/v1/chat/completions'))
      await chat(text)
      return (await request).postDataJSON().messages.filter((m) => m.role === 'user').at(-1).content
    }

    await step('Attach a PDF with text, which needs no model that reads pictures', async () => {
      await attach('report.pdf', 'application/pdf', await madePdf('<p>The secret word is pelican, on page one.</p><p style="break-before: page">The second page speaks of herons.</p>'))
      await visible(button(page, 'Remove report.pdf'))
      await visible(page.getByText('2 pages', { exact: true }))
      const sent = await sends('What is the secret word?')
      check(typeof sent === 'string' && /Page 1 of "report.pdf"[\s\S]*pelican[\s\S]*Page 2[\s\S]*herons[\s\S]*secret word\?$/.test(sent), 'The text of the PDF was not sent: ' + JSON.stringify(sent))
    })

    await step('Send a picture', async () => {
      await attach('a.png', 'image/png', await page.screenshot())
      await visible(dialog(page).getByText(/more memory/))
      await at.dialogOk(page, 'Open the settings').click()
      const row = at.setting(page, 'HALOGEN_VISION_TOWER')
      await row.getByRole('switch').click()
      await at.apply(page).click()
      await visible(at.engineState(page, /^(Installing|Starting)$/))
      await visible(at.engineState(page, 'Running'), 90)
      await at.nav(page, 'Chat').click()
      await at.newChat(page).click()
      await attach('a.png', 'image/png', await page.screenshot())
      await visible(button(page, 'Remove picture 1'))
      await chat('What is this?')
      await visible(page.getByRole('img', { name: 'Picture 1' }))
    })

    await step('Attach a scanned page, a video and a text file', async () => {
      await at.newChat(page).click()
      const picture = (await page.screenshot()).toString('base64')
      await attach('scan.pdf', 'application/pdf', await madePdf(`<img style="width: 100%" src="data:image/png;base64,${picture}">`))
      await visible(page.getByText('1 page, read as a picture'))
      let sent = await sends('What does the scan say?')
      check(Array.isArray(sent) && sent.filter((p) => p.type === 'image_url').length === 1, 'The scan was not sent as a picture')

      await at.newChat(page).click()
      const video = await page.evaluate(async () => {
        const c = document.createElement('canvas')
        c.width = 320; c.height = 240
        const g = c.getContext('2d'), recorder = new MediaRecorder(c.captureStream(20), { mimeType: 'video/webm' }), bits = []
        recorder.ondataavailable = (e) => bits.push(e.data)
        const done = new Promise((r) => { recorder.onstop = r })
        recorder.start()
        const began = performance.now()
        while (performance.now() - began < 3000) {
          g.fillStyle = performance.now() - began < 1500 ? '#c00' : '#00c'
          g.fillRect(0, 0, 320, 240)
          await new Promise((r) => setTimeout(r, 50))
        }
        recorder.stop()
        await done
        const all = new Uint8Array(await new Blob(bits).arrayBuffer())
        let s = ''
        for (const b of all) s += String.fromCharCode(b)
        return btoa(s)
      })
      await attach('clip.webm', 'video/webm', Buffer.from(video, 'base64'))
      await visible(page.getByText(/^0:0[23] long, seen as 4 still pictures, without sound$/))
      sent = await sends('What happens?')
      check(Array.isArray(sent) && sent.filter((p) => p.type === 'image_url').length === 4 && /still pictures/.test(sent[0].text), 'The video was not sent as still pictures')
      // The first is red, the last is blue: the pictures are from the moments they say.
      const colour = (url) => page.evaluate(async (u) => {
        const img = new Image()
        img.src = u
        await img.decode()
        const c = document.createElement('canvas'), g = c.getContext('2d')
        g.drawImage(img, 0, 0, 1, 1)
        return [...g.getImageData(0, 0, 1, 1).data]
      }, url)
      const frames = sent.filter((p) => p.type === 'image_url').map((p) => p.image_url.url)
      const [first, last] = [await colour(frames[0]), await colour(frames[3])]
      check(first[0] > 150 && first[2] < 80 && last[2] > 150 && last[0] < 80, `Wrong moments of the video: ${first} and ${last}`)

      await at.newChat(page).click()
      await attach('notes.md', '', Buffer.from('# Shopping\n\nTwo lemons'))
      await visible(page.getByText('Text file', { exact: true }))
      check(/Two lemons/.test(await sends('What is on the list?')), 'The text file was not sent')
      await attach('a.docx', 'application/vnd.openxmlformats-officedocument.wordprocessingml.document', Buffer.from('PK'))
      await visible(page.getByText(/It takes pictures, PDFs, videos and text files/))
      await page.getByRole('alert').getByRole('button', { name: 'Close' }).click()
      await at.newChat(page).click()
    })

    let value
    await step('Change a setting and apply it', async () => {
      await menu(page, 'Engines')
      await at.engineLink(page).click()
      const row = at.setting(page, SETTING)
      await visible(row)
      const input = at.settingInput(row)
      value = (await input.inputValue()) === '2' ? '4' : '2'
      if (await input.evaluate((e) => e.tagName) === 'SELECT') await input.selectOption(value)
      else await input.fill(value)
      await visible(at.unsaved(page))
      await at.apply(page).click()
      await visible(at.engineState(page, /^(Installing|Starting)$/))
      await visible(at.engineState(page, 'Running'), 90)
      check(await at.settingInput(at.setting(page, SETTING)).inputValue() === value, 'The page went back to the old value')
    })
    if (!MOCK) {
      await step('The container runs with the new value', async () => {
        await at.tab(page, /^Log/).click()
        await until('the container command', 10, async () => (await at.command(page).innerText().catch(() => '')).includes(SETTING))
        const text = await at.command(page).innerText()
        check(new RegExp(SETTING + `=['"]?` + value).test(text), `The command lacks ${SETTING}=${value}:\n${text}`)
        const reply = await chat('Please show your settings')
        check(reply.includes(`${SETTING}=${value}`), 'The engine itself reports other settings: ' + reply)
      })
    }

    // On a development machine, a minute of doing nothing counts as a second.
    if (own) await step('Sleep when idle: the engine stops, says so, and a message wakes it', async () => {
      await page.goto(base + '/#/engines/halogen')
      const after = page.getByLabel('Sleep when idle')
      await after.selectOption('15')
      await visible(at.engineState(page, 'Asleep'), 60)
      await page.goto(base + '/#/dashboard')
      await visible(page.getByText(/^Asleep .*The next message or request wakes it/))
      await shot('asleep')
      await page.goto(base + '/#/chat')
      await visible(page.getByText(/^The model is asleep\./))
      check((await chat('Good morning')).trim(), 'No answer after waking')
      await page.goto(base + '/#/engines/halogen')
      await visible(at.engineState(page, 'Running'))
      await after.selectOption('0')
      await visible(page.getByText('The engine stays awake'))
    })
    if (own) await step('A million tokens: the note, the memory, and back', async () => {
      await page.goto(base + '/#/engines/halogen/settings')
      const row = at.setting(page, 'HALOGEN_CTX')
      await at.settingInput(row).selectOption('1048576')
      await visible(row.getByText(/YaRN/))
      await sleep(800)
      await shot('million-tokens')
      await button(page, 'Discard').click()
      await row.getByText(/YaRN/).waitFor({ state: 'detached' })
      await at.setting(page, 'HALOGEN_CACHE_DIR').scrollIntoViewIfNeeded()
      await shot('disk-cache')
    })

    await step('Turn the IOMMU off later, then not after all', async () => {
      await page.goto(base + '/#/settings/chips')
      const card = page.getByRole('button', { name: /IOMMU off/ })
      await card.click()
      await visible(dialog(page).getByText(/Less protection/))
      await shot('iommu-dialog')
      await dialog(page).getByRole('radio', { name: 'Restart at a time I choose' }).check()
      await at.dialogOk(page, 'Restart later').click()
      await visible(page.getByText('The IOMMU is turned off at the next restart of the machine.'))
      await shot('iommu-waits')
      await button(page, 'Don’t change it').click()
      await page.getByText('The IOMMU is turned off at the next restart').waitFor({ state: 'detached' })
      check(await card.getAttribute('aria-pressed') === 'false', 'The IOMMU should still be on')
    })

    if (own) await step('Copy a model from a share, after a wrong password', async () => {
      await page.goto(base + '/#/models/share')
      await button(page, 'Connect a share').click()
      await dialog(page).getByLabel('Server').fill('nas')
      await dialog(page).getByLabel('Shared folder').fill('llm')
      await dialog(page).getByLabel(/^Name/).fill('tester')
      await dialog(page).getByLabel(/^Password/).fill('wrong')
      await at.dialogOk(page, 'Connect').click()
      await visible(dialog(page).getByText(/doesn't accept this name and password/))
      await shot('share-refused')
      await dialog(page).getByLabel(/^Password/).fill('secret')
      await at.dialogOk(page, 'Connect').click()
      await visible(page.getByRole('heading', { name: 'llm on nas' }))
      const theirs = page.getByRole('region', { name: 'The share' })
      const mine = page.getByRole('region', { name: 'This machine' })
      await theirs.getByLabel('Pick qwen38-27b-ht4 on the share').first().waitFor({ timeout: 60000 })
      await visible(page.getByText('Read only: models can only be copied from it.'))
      await shot('share-both-sides')
      const toMachine = button(page, 'Copy the picked models to this machine')
      check(await toMachine.isDisabled(), 'Nothing is picked yet')
      await theirs.locator('li', { hasText: 'in My tune' }).getByRole('checkbox').check()
      await toMachine.click()
      await shot('share-confirm')
      await at.dialogOk(page, 'Copy').click()
      await theirs.locator('li', { hasText: 'in My tune' }).getByText('On this machine', { exact: true }).waitFor({ timeout: 60000 })
      await shot('share-copied')

      await button(page, 'Change llm on nas').click()
      await dialog(page).getByLabel(/Copy models both ways/).check()
      await at.dialogOk(page, 'Connect').click()
      await visible(page.getByText('Models can be copied both ways.'))
      const row = mine.locator('li', { hasText: 'qwen38-27b-ht4' })
      // It came from the share, so it is there already.
      await row.getByText('On the share', { exact: true }).waitFor({ timeout: 60000 })
      const other = mine.locator('li', { hasText: 'Not on the share' }).first()
      if (await other.count()) {
        const name = await other.locator('b').innerText()
        await other.getByRole('checkbox').check()
        await button(page, 'Copy the picked models to the share').click()
        await visible(dialog(page).getByText(/halOS may write there/))
        await shot('share-send-confirm')
        await at.dialogOk(page, 'Copy').click()
        await mine.locator('li', { hasText: name }).getByText('On the share', { exact: true }).waitFor({ timeout: 60000 })
        await shot('share-sent')
      } else check(false, 'There should be a model to send')
    })

    if (own) await step('A newer version of a model: update it, then go back', async () => {
      const fake = (body) => fetch(hf + '/_fake', { method: 'POST', body: JSON.stringify(body) })
      const repo = 'loom-examples/Qwen3-4B-loom'
      await page.goto(base + '/#/models/get')
      await page.getByRole('searchbox').fill(repo)
      await button(page, 'Search').click()
      await button(page, /^Download/).click()
      await visible(at.finished(at.card(page, 'Qwen3-4B-loom')), 60)
      await fake({ publish: repo })
      await page.goto(base + '/#/models/installed')
      // Where the columns stand. A check that finds something must not move them.
      const columns = () => page.locator('.mr-size, .mr-do').evaluateAll((all) => [...new Set(all.map((e) => e.className + ' ' + Math.round(e.getBoundingClientRect().x)))].sort().join())
      await visible(button(page, 'Details of Qwen3-4B-loom'))
      const before = await columns()
      await button(page, 'Check for newer versions').click()
      await visible(page.getByText('Newer version', { exact: true }))
      check(await columns() === before, 'The columns moved: ' + before + ' became ' + await columns())
      await button(page, 'Details of Qwen3-4B-loom').click()
      await button(page, 'Update Qwen3-4B-loom').click()
      await visible(dialog(page).getByText(/to download/))
      await shot('model-update')
      await at.dialogOk(page, 'Download').click()
      await visible(at.finished(at.card(page, 'Qwen3-4B-loom, newer version')), 60)
      await page.goto(base + '/#/models/installed')
      await button(page, 'Details of Qwen3-4B-loom').click()
      await visible(page.getByText(/The version before is still here/))
      await shot('model-updated')
      await button(page, 'Go back to the earlier Qwen3-4B-loom').click()
      await at.dialogOk(page, 'Go back').click()
      await visible(button(page, 'Update Qwen3-4B-loom'))
      // The list can be new before the dialog is gone, and nothing can be typed under a dialog.
      await dialog(page).waitFor({ state: 'detached' })
    })

    if (own) await step('An adapter for a model: find it, get it, turn it on and delete it', async () => {
      await page.goto(base + '/#/models/get')
      await page.getByRole('searchbox').fill('peonist-ai/halogen-qwen3.8-27b-ht4')
      await button(page, 'Search').click()
      await button(page, /^Download/).click()
      await visible(at.finished(at.card(page, /3\.8-27b/i)), 120)
      await page.goto(base + '/#/models/installed')
      await button(page, /^Details of .*3\.8.27B/i).click()
      await button(page, /^Add an adapter/).click()
      const repo = 'halos-test/Qwen3.8-27B-pirate-talk-lora'
      await button(dialog(page), 'Look at ' + repo).click()
      await button(dialog(page), 'Download ' + repo).click()
      const use = page.getByRole('switch', { name: 'Use Qwen3.8-27B-pirate-talk-lora' })
      await visible(use)
      await use.click()
      await visible(page.getByText('1 adapter on'))
      await shot('adapters')
      await button(page, 'Delete Qwen3.8-27B-pirate-talk-lora').click()
      await at.dialogOk(page, 'Delete').click()
      await use.waitFor({ state: 'detached' })
      // A Loom package takes them too, the same way.
      await button(page, 'Details of Qwen3-4B-loom').click()
      await button(page, 'Add an adapter to Qwen3-4B-loom').click()
      const small = 'halos-test/Qwen3-4B-pirate-talk-lora'
      await button(dialog(page), 'Look at ' + small).click()
      await button(dialog(page), 'Download ' + small).click()
      const its = page.getByRole('switch', { name: 'Use Qwen3-4B-pirate-talk-lora' })
      await visible(its)
      await its.click()
      await visible(page.getByText('1 adapter on'))
      await shot('adapters-loom')
      await button(page, 'Delete Qwen3-4B-pirate-talk-lora').click()
      await at.dialogOk(page, 'Delete').click()
      await its.waitFor({ state: 'detached' })
      // A model that can't take one says why.
      await button(page, /^Details of .*Flash-Next/i).first().click()
      await visible(page.getByText('takes adapters for Qwen3.8-27B only'))
    })

    await step('Create an API key', async () => {
      await menu(page, 'Users and keys')
      await at.tab(page, 'API keys').click()
      await at.createKey(page).click()
      await at.dialogName(page).fill('test app')
      await page.getByLabel('Stops working').selectOption('7')
      await at.dialogOk(page, 'Create').click()
      await visible(at.secret(page))
      secret = (await at.secret(page).innerText()).trim()
      check(/^hal_\S{16,}$/.test(secret), 'The secret looks wrong: ' + secret.slice(0, 8) + '…')
      await at.secretDone(page).click()
      await visible(at.row(page, 'test app'))
      check(!(await page.content()).includes(secret), 'The secret is still on the page')
    })
    if (!MOCK) {
      await step('Call /v1/chat/completions with the key, and without', async () => {
        const good = await program(secret)
        check(good.status === 200 && good.body.choices?.[0]?.message?.content, `With the key: ${good.status} ${JSON.stringify(good.body).slice(0, 300)}`)
        const none = await program()
        check(none.status === 401, 'Without a key: ' + none.status + ', expected 401')
      })
      await step('Token totals on the dashboard, and by key in Reporting', async () => {
        await page.goto(base + '/#/credentials/keys')
        await visible(at.row(page, 'test app').getByText(/^[A-Z][a-z]{2} \d+, \d{4}$/))
        await shot('keys')
        await page.goto(base + '/#/dashboard')
        await visible(page.getByRole('heading', { name: 'Tokens', exact: true }))
        await shot('dashboard-tokens')
        await page.getByRole('link', { name: 'See who used them' }).click()
        await button(page, 'API keys').click()
        await visible(at.row(page, 'test app'))
        await button(page, 'Users').click()
        const names = async () => page.locator('table tbody th').allInnerTexts()
        await button(page, 'Name').click()
        const up = await names()
        await visible(page.locator('th[aria-sort=ascending]'))
        await button(page, 'Name').click()
        check(up.join() === (await names()).reverse().join(), 'The order did not turn around: ' + up)
        await shot('tokens')
        await page.setViewportSize({ width: 390, height: 844 })
        await visible(page.getByLabel('Sort by'))
        await shot('tokens-phone')
        await page.setViewportSize({ width: 1280, height: 900 })
      })
    }
    await step('Connect an app: make a key, and find it in the settings', async () => {
      await menu(page, 'Connect an app')
      await at.tab(page, 'Claude Code').click()
      const settings = page.locator('main pre')
      check((await settings.innerText()).includes('YOUR_KEY'), 'The settings must say where the key goes')
      await button(page, 'Make a key').click()
      await at.dialogOk(page, 'Create').click()
      await visible(page.getByText(/^Made now\./))
      const env = JSON.parse(await settings.innerText()).env
      check(/^hal_\S{16,}$/.test(env.ANTHROPIC_AUTH_TOKEN), 'The new key is not in the settings')
      if (!MOCK) {
        check((await program(env.ANTHROPIC_AUTH_TOKEN)).status === 200, 'The new key does not work')
        const { data } = await fetch(base + '/v1/models', { headers: { authorization: 'Bearer ' + env.ANTHROPIC_AUTH_TOKEN } }).then((r) => r.json())
        check(data.some((m) => m.id === env.ANTHROPIC_MODEL), 'The settings name another model: ' + env.ANTHROPIC_MODEL)
      }
      await shot('connect')
      await page.goto(base + '/#/credentials/keys')
      await visible(at.row(page, 'Claude Code'))
      check(!(await page.content()).includes(env.ANTHROPIC_AUTH_TOKEN), 'The key is still on the page')
    })

    if (!MOCK) {
      await step('A limit on the key stops it, and more goes on', async () => {
        await page.goto(base + '/#/credentials/keys')
        const limit = async (choice, every, most, five) => {
          await at.row(page, 'test app').getByRole('button', { name: 'Limit of test app' }).click()
          await dialog(page).getByLabel('Limit', { exact: false }).first().selectOption(choice)
          if (every) await dialog(page).getByLabel('Starts again').selectOption(every)
          if (most) await dialog(page).getByLabel('Most tokens', { exact: false }).first().fill(most)
          if (five) await dialog(page).getByLabel('Most tokens in 5 hours').fill(five)
          await at.dialogOk(page, 'Save').click()
          await dialog(page).waitFor({ state: 'detached' })
        }
        await limit('custom', 'day', '1')
        await visible(at.row(page, 'test app').getByText('Used up'))
        await shot('limit')
        const no = await program(secret)
        check(no.status === 429 && no.body.error?.code === 'insufficient_quota', `Over the limit: ${no.status} ${JSON.stringify(no.body)}`)
        await limit('custom', 'month', '1000000')
        await visible(at.row(page, 'test app').getByText(/ of 1 million this month/))
        check((await program(secret)).status === 200, 'It must answer again under a higher limit')
        await limit('custom', 'week', '1000000', '1')
        await visible(at.row(page, 'test app').getByText('Used up'))
        check((await program(secret)).status === 429, 'The 5 hours are used up')
        await limit('preset:Pro')
        await visible(at.row(page, 'test app').getByText(/ of 20 million this week/))
        await shot('preset')
        check((await program(secret)).status === 200, 'It must answer under a preset')
        await page.goto(base + '/#/credentials/limits')
        await page.getByRole('group', { name: 'Pro' }).getByLabel('A week').fill('30000000')
        await page.getByLabel(/^Day/).selectOption('4')
        // The room for memories has a Save of its own, further up.
        await button(page.locator('form').filter({ has: page.getByLabel(/^Day/) }), 'Save').click()
        await visible(page.getByText('Saved'))
        await shot('limits')
        await page.goto(base + '/#/credentials/keys')
        await visible(at.row(page, 'test app').getByText(/ of 30 million this week/))
        await limit('')
        await visible(at.row(page, 'test app').getByText('None'))
      })
      await step('What the electricity costs, and whether the machine paid for itself', async () => {
        await page.goto(base + '/#/dashboard')
        const panel = page.locator('section').filter({ has: page.getByRole('heading', { name: 'Electricity Costs' }) })
        await button(panel, 'Set your electricity price').click()
        await dialog(page).getByLabel(/^Electricity/).fill('14')
        await visible(dialog(page).getByText('For 14 cents, write 0.14.'))
        await dialog(page).getByLabel(/^Electricity/).fill('0.14')
        await at.dialogOk(page, 'Save').click()
        await visible(panel.locator('dd.big').getByText(/^\$/))
        await panel.getByRole('link').click()
        await visible(page.getByRole('heading', { name: 'Each day' }))
        await button(page, 'Turn on').click()
        await dialog(page).getByLabel(/^What you paid/).fill('2000')
        await at.dialogOk(page, 'Save').click()
        await visible(page.getByText(/after 7 days of use/))
        await shot('costs')
        await button(page, 'Turn off').click()
        await visible(button(page, 'Turn on'))
        await button(page, 'Read the prices again').click()
        const row = page.locator('tbody tr').first()
        await visible(row.getByText(/^\$/).first())
        await row.getByRole('button', { name: /^Price of/ }).click()
        await dialog(page).getByLabel('Input', { exact: true }).fill('5')
        await dialog(page).getByLabel('Output', { exact: true }).fill('10')
        await at.dialogOk(page, 'Save').click()
        await visible(row.getByText('$10.00', { exact: true }))
        await shot('prices')
        await row.getByRole('button', { name: /^Price of/ }).click()
        await button(dialog(page), 'Use the public price again').click()
        await row.getByText('Your price').waitFor({ state: 'detached' })
        // Another currency, at the rate halOS read, and the cost behind the token totals.
        await page.getByLabel('Show money in').selectOption('GBP')
        await visible(row.getByText(/£/).first())
        await page.goto(base + '/#/dashboard')
        await visible(page.locator('section').filter({ has: page.getByRole('heading', { name: 'Tokens', exact: true }) }).locator('.cost').first())
        await page.goto(base + '/#/reporting/costs')
        await page.getByLabel('Show money in').selectOption('')
      })
      await step('What halOS itself uses', async () => {
        await page.goto(base + '/#/dashboard')
        await page.getByText(/^halOS itself uses [\d.]+ MB of memory/).click()
        await visible(page.getByText('Web page, API and downloads'))
        await visible(page.locator('.leg, section').getByText('halOS', { exact: true }).first())
        await shot('own')
      })
    }
    await step('Revoke the key', async () => {
      await page.goto(base + '/#/credentials/keys')
      await at.revoke(at.row(page, 'test app')).click()
      await at.dialogOk(page, 'Revoke').click()
      await at.row(page, 'test app').waitFor({ state: 'detached' })
      if (!MOCK) { const r = await program(secret); check(r.status === 401, 'A revoked key: ' + r.status + ', expected 401') }
    })

    await step('A Hugging Face token: a wrong one is refused, a right one shows its account', async () => {
      await page.goto(base + '/#/models/get')
      await page.getByRole('link', { name: 'Add your token' }).click()
      await visible(page.getByRole('heading', { name: 'Hugging Face token' }))
      await page.getByLabel('Token', { exact: true }).fill('hf_wrong')
      await button(page, 'Check and save').click()
      await visible(page.getByText(/doesn't accept this token/))
      await shot('hf-refused')
      await page.getByLabel('Token', { exact: true }).fill('hf_stranger')
      await button(page, 'Check and save').click()
      await visible(page.getByText('tester', { exact: true }))
      await visible(page.getByText(/one of the type Read/))
      await shot('hf-saved')
      await page.goto(base + '/#/models/get')
      await page.getByRole('searchbox').fill('johnlockejrr/Qwen3.8-Flash-Next-HGN')
      await button(page, 'Search').click()
      await visible(page.getByRole('link', { name: 'huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN' }))
      await shot('hf-terms')
      await page.goto(base + '/#/credentials/huggingface')
      await button(page, 'Remove').click()
      await at.dialogOk(page, 'Remove').click()
      await visible(button(page, 'Check and save'))
    })

    if (!MOCK) await step('A search shows what an engine here runs, and the rest on request', async () => {
      await page.goto(base + '/#/models/get')
      await page.getByRole('searchbox').fill('qwen')
      await button(page, 'Search').click()
      const others = page.getByText('No engine for it', { exact: true })
      await visible(button(page, 'Show them'))
      check(await others.count() === 0, 'Models without an engine show at once')
      await shot('search')
      await button(page, 'Show them').click()
      await visible(others.first())
      await shot('search-all')
      await button(page, 'Hide them').click()
      check(await others.count() === 0, 'They should be hidden again')
      await page.getByRole('searchbox').fill('')
      await visible(page.getByText('Recommended first, then the most downloaded.'))
    })

    if (!MOCK) await step('Models of every engine, one engine’s own, and the filters', async () => {
      await page.goto(base + '/#/models/get')
      const section = (name) => page.locator('section').filter({ has: page.getByRole('heading', { level: 2, name, exact: true }) })
      await visible(section('llama.cpp'))
      await visible(section('stable-diffusion.cpp').getByRole('button', { name: 'Download Z-Image Turbo' }))
      await shot('get-models')
      await page.goto(base + '/#/models/get/llama')
      await visible(section('llama.cpp'))
      check(await section('Halogen Flash').count() + await section('Halogen').count() === 0, 'Another engine’s models show')
      await visible(button(page, 'See versions of ggml-org/gpt-oss-120b-GGUF'))
      for (const out of ['Huge-900B', 'embeddinggemma-300M']) check(await button(page, 'See versions of ggml-org/' + out + '-GGUF').count() === 0, out + ' is offered as popular')
      await shot('engine-models')
      await page.getByLabel('Parameters').selectOption('Over 100B')
      await visible(page.getByRole('heading', { level: 3, name: 'gpt-oss-120b-GGUF' }))
      check(await page.getByRole('heading', { level: 3, name: 'SmolLM3-3B-GGUF' }).count() === 0, 'A small model passes the filter')
      await button(page, 'Clear filters').click()
      await visible(section('Halogen'))
      await button(page, 'Pictures').click()
      check(await section('llama.cpp').count() === 0, 'A model that makes no pictures passes the filter')
      await button(page, 'All').click()
      await button(page, 'Model').click()
      await button(page, 'Versions of Qwen4-35B-A3B').click()
      await visible(page.getByText('Runs on').first())
      await shot('by-model')
    })

    if (!MOCK) await step('Every page says so when an update restarts the machine', async () => {
      await page.route('**/api/overview', async (r) => {
        const answer = await r.fetch()
        await r.fulfill({ response: answer, json: { ...await answer.json(), restarting: true } })
      })
      await visible(page.getByRole('heading', { name: 'Restarting' }))
      // Waits for an answer that is on its way: without that, it fails on a slow machine.
      await page.unrouteAll({ behavior: 'wait' })
      await page.reload()
    })

    if (!MOCK) await step('An open page loads again after an update, and keeps the message being written', async () => {
      await page.goto(base + '/#/chat')
      await page.getByLabel('Your message').fill('Half a thought')
      await page.evaluate(() => { window.before = true })
      let answers = 0
      await page.route('**/api/overview', async (r) => {
        const answer = await r.fetch()
        // The page reloads meanwhile, and Playwright can have answered this one itself by then.
        await r.fulfill({ response: answer, json: { ...await answer.json(), ...(!answers++ && { version: '9.9.9' }) } }).catch(() => {})
      })
      await page.waitForFunction(() => !window.before)
      // Waits for an answer that is on its way: without that, it fails on a slow machine.
      await page.unrouteAll({ behavior: 'wait' })
      await visible(page.getByLabel('Your message'))
      check(await page.getByLabel('Your message').inputValue() === 'Half a thought', 'The message is gone')
      await page.getByLabel('Your message').fill('')
    })

    const WARNING = 'WARNING: This model has had its refusals removed'
    if (!MOCK) await step('A model that is here is not offered again, and its other versions are', async () => {
      const repo = 'peonist-ai/halogen-qwen3.8-flash-next'
      await page.goto(base + '/#/models/get')
      await page.getByRole('searchbox').fill('flash-next')
      await button(page, 'Search').click()
      await visible(page.getByText(/You already have/).first())
      // Another engine's model of the same name is another download, so only Halogen's part counts.
      const halogen = page.locator('section').filter({ has: page.getByRole('heading', { name: 'Halogen' }) })
      check(await halogen.getByRole('button', { name: 'Download Qwen3.8-Flash-Next' }).count() === 0, 'It is offered again')
      await shot('find-here')
      await button(page, /^Show what you have/).first().click()
      await button(page, 'Other versions of ' + repo).click()
      const here = page.locator('.mitem label').filter({ hasText: 'Installed' })
      await visible(here)
      check(await here.getByRole('radio').isDisabled(), 'The version that is here can be downloaded again')
      await shot('find-versions')
      await page.goto(base + '/#/models/installed')
      await visible(page.getByRole('heading', { name: 'Room for models' }))
      await shot('installed')
    })
    if (!MOCK) await step('A model without refusals: the banner, and a warning to accept', async () => {
      await page.goto(base + '/#/models/get')
      const card = page.locator('.mitem').filter({ hasText: WARNING })
      if (!await card.count()) await page.getByRole('button', { name: /^Show all \d+ for Halogen/ }).click()
      await visible(card.getByRole('heading', { name: 'NemoChonk Nano', exact: true }))
      await shot('refusals-card')
      await card.getByRole('button', { name: /^Download/ }).click()
      const ok = at.dialogOk(page, 'Accept and download')
      check(await ok.isDisabled(), 'It can be downloaded without accepting')
      await dialog(page).getByRole('checkbox').check()
      await shot('refusals-dialog')
      await ok.click()
      await visible(at.finished(at.card(page, 'NemoChonk Nano')), 90)
      await page.goto(base + '/#/models/installed')
      const mark = page.getByRole('button', { name: 'Refusals removed', exact: true })
      const tip = page.getByRole('tooltip').filter({ hasText: /Accepted by halos_admin on/ })
      await visible(mark)
      check(await page.getByText(WARNING).count() === 0, 'The banner stays after it was accepted')
      check(await tip.isHidden(), 'The note shows without being asked')
      await mark.hover()
      await visible(tip)
      await shot('refusals-installed')
      // Search and filter narrow the list, and give it all back.
      const rows = page.getByRole('button', { name: /^Details of / })
      const all = await rows.count()
      await page.getByRole('searchbox', { name: 'Search your models' }).fill('nemo')
      await visible(page.getByText(/^\d+ of \d+ models$/))
      check(await rows.count() > 0 && await rows.count() < all, 'The search narrows nothing: ' + await rows.count() + ' of ' + all)
      await button(page, 'Show all').first().click()
      check(await rows.count() === all, 'Not everything came back')
      await rows.first().click()
      check(await rows.first().getAttribute('aria-expanded') === 'true', 'The row does not open')
      await shot('installed-open')
      await button(page, 'Use NemoChonk Nano').click()
      await at.dialogOk(page, 'Switch').click()
      await visible(page.getByText('Ready to answer.', { exact: false }), 90)
      await visible(page.getByRole('button', { name: 'Refusals removed', exact: true }).first())
      await shot('refusals-dashboard')
    })

    // Every engine file and add-on file. A new one fails here until it can be installed and uninstalled.
    if (own) await step('Every engine and add-on has an Uninstall button, also while it is busy', async () => {
      const ids = (dir) => fs.readdirSync(path.join(__dirname, '..', dir)).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5)).sort()
      const card = (name) => page.locator('main section').filter({ has: page.getByRole('heading', { level: 3, name, exact: true }) })
      // Says why not, or asks first. Either way nothing is taken off the drive here.
      const press = async (where, says) => {
        await where.getByRole('button', { name: /^Uninstall/ }).click()
        if (says) return visible(page.getByText(says).first())
        await visible(dialog(page))
        await button(dialog(page), 'Cancel').click()
        await dialog(page).waitFor({ state: 'detached' })
      }
      await page.goto(base + '/#/engines')
      for (const id of ids('engines')) {
        const name = JSON.parse(fs.readFileSync(path.join(__dirname, '../engines', id + '.json'))).name
        const install = card(name).getByRole('button', { name: 'Install ' + name })
        const uninstall = card(name).getByRole('button', { name: 'Uninstall ' + name })
        await visible(install.or(uninstall).first())
        if (await install.isVisible()) await install.click()
        await visible(uninstall, 60)
      }
      // While it starts, it stays.
      const halogen = card('Halogen Flash Server')
      await halogen.getByRole('button', { name: /^(Start|Try again|Wake up)$/ }).or(halogen.getByRole('button', { name: 'Stop', exact: true })).first().waitFor()
      if (await halogen.getByRole('button', { name: 'Stop', exact: true }).isVisible()) {
        await halogen.getByRole('button', { name: 'Stop', exact: true }).click()
        await button(dialog(page), 'Stop').click()
      }
      await halogen.getByRole('button', { name: 'Start', exact: true }).click()
      await visible(halogen.getByRole('button', { name: 'Cancel start' }))
      await press(halogen, /It is starting|starting an engine/)
      await visible(halogen.getByRole('button', { name: 'Stop', exact: true }), 60)
      await press(halogen, /It is running/)
      // Where each add-on's button is. A new one needs its place here.
      const places = {
        audio: async () => { await page.goto(base + '/#/engines'); return card('audio.cpp') },
        images: async () => { await page.goto(base + '/#/engines'); return card('stable-diffusion.cpp') },
        comfyui: async () => {
          await page.goto(base + '/#/chat/comfyui')
          await page.getByLabel('I understand what custom nodes can do').check()
          await button(page, 'Download ComfyUI').click()
          await visible(button(page, 'Uninstall ComfyUI'), 60)
          await button(page, 'Start').click()
          await visible(button(page, 'Stop'))
          return page.locator('main')
        },
        searxng: async () => {
          await page.goto(base + '/#/settings/web')
          await button(page, /^SearXNG/).click()
          await button(page, 'Install SearXNG').click()
          await visible(page.locator('dialog.settings').getByRole('button', { name: 'Uninstall', exact: true }), 60)
          await button(page, /^Brave/).click()
          await visible(button(page, 'Uninstall SearXNG'))
          return page.locator('dialog.settings')
        },
        folding: async () => {
          await page.goto(base + '/#/settings/folding')
          await page.getByRole('switch', { name: 'Folding@home' }).click()
          await visible(page.locator('dialog.settings').getByRole('button', { name: 'Uninstall' }), 60)
          return page.locator('dialog.settings')
        },
      }
      for (const id of ids('crates/halos/src')) {
        check(places[id], `The add-on ${id} has no Uninstall button that this test knows of`)
        const where = await places[id]()
        await press(where, id === 'comfyui' ? /It is running/ : id === 'folding' ? /turned on/ : null)
      }
    })

    await step('Seasonal touches: there on New Year, gone with the switch, and none on another day', async () => {
      const other = await (await browser.newContext({ storageState: await page.context().storageState() })).newPage()
      await other.clock.setFixedTime(new Date(2027, 0, 1, 12))
      await other.goto(base + '/#/dashboard')
      await visible(other.getByText('Happy New Year'))
      await other.goto(base + '/#/settings/appearance')
      await other.getByRole('switch', { name: 'Seasonal touches' }).click()
      await other.getByText('Happy New Year').waitFor({ state: 'detached' })
      check(await other.locator('.fall').count() === 0, 'Something still falls')
      await other.getByRole('switch', { name: 'Seasonal touches' }).click()
      await visible(other.getByText('Happy New Year'))
      await other.goto(base + '/#/dashboard')
      await other.clock.setFixedTime(new Date(2027, 6, 1, 12))
      await other.reload()
      await visible(button(other, 'Account'))
      check(await other.locator('.fall, .greet').count() === 0, 'An ordinary day is dressed up')
      await other.context().close()
    })
    await step('Add a user and sign in as them', async () => {
      await page.goto(base + '/#/credentials/users')
      await at.addUser(page).click()
      await at.dialogName(page).fill(USER.name)
      await at.dialogPassword(page).fill(USER.password)
      await at.dialogOk(page, 'Add user').click()
      await visible(at.row(page, USER.name))
      await at.account(page).click()
      await at.signOut(page).click()
      check((await at.name(page).inputValue()) === '' && !(await page.content()).includes('halos_admin'), 'The sign-in page names the main admin')
      await visible(at.signInTitle(page))
      await at.name(page).fill(USER.name)
      await at.password(page).fill(USER.password)
      await at.signIn(page).click()
      await at.nav(page, 'Account').click()
      await visible(at.nav(page, 'My access'))
      const pages = (await at.navAll(page).allInnerTexts()).map((x) => x.trim())
      check(pages.join() === 'Connect an app,My access,Help', 'A user should see only Connect an app, My access and Help beside Chat, and sees: ' + pages.join(', '))
      await chat('Hello, I am Sam')
      const sections = (await at.navAll(page).and(page.locator(':not(.past)')).allInnerTexts()).map((x) => x.trim()).join()
      check(sections === 'New chat,Artifacts,Memories', 'A user sees sections of Chat that the chosen model can\'t use: ' + sections)
      if (!MOCK) {
        const mark = page.getByRole('button', { name: 'Refusals removed', exact: true }).first()
        await mark.click()
        const tip = page.getByRole('tooltip').filter({ hasText: /Accepted on/ }).first()
        await visible(tip)
        check(!(await tip.innerText()).includes('halos_admin'), 'A user is told who accepted it')
        await shot('refusals-chat')
      }
    })

    if (!MOCK) await step('Sign out in the middle of a reply: it ends, and the next person doesn\'t get the chat', async () => {
      // An engine that goes on writing until the test says so.
      await page.evaluate(() => {
        const real = window.fetch
        window.fetch = (url, how) => {
          if (!String(url).startsWith('/v1/')) return real(url, how)
          window.reply = how.signal
          const line = new TextEncoder().encode('data: ' + JSON.stringify({ choices: [{ delta: { content: 'And then ' } }] }) + '\n\n')
          return Promise.resolve(new Response(new ReadableStream({ start(c) { c.enqueue(line); window.finish = () => { try { c.enqueue(line); c.close() } catch { /* ended by the page */ } } } })))
        }
      })
      await at.message(page).fill('Tell me more')
      await at.send(page).click()
      await visible(at.reply(page).getByText('And then'))
      // On another page, where the chat isn't on screen, so only signing out can end it.
      await menu(page, 'My access')
      await at.account(page).click()
      await at.signOut(page).click()
      await visible(at.signIn(page)) // not the title: My access has a heading with these words too
      await until('the reply to end with its reader\'s session', 5, () => page.evaluate(() => window.reply.aborted))
      await page.goto(base + '/#/dashboard')
      await at.name(page).fill('halos_admin')
      await at.password(page).fill(PASSWORD)
      await at.signIn(page).click()
      await visible(at.title(page, 'Overview'))
      // The end of the reply is when the page would save the chat, now for the one who is signed in.
      const saved = []
      const see = (r) => { if (r.method() === 'PUT' && r.url().includes('/api/chats/')) saved.push(r.url()) }
      page.on('request', see)
      await page.evaluate(() => { window.finish(); return fetch('/api/overview').then(() => new Promise((r) => setTimeout(r, 300))) })
      page.off('request', see)
      const chats = await page.evaluate(() => fetch('/api/chats').then((r) => r.json()))
      check(!saved.length && !chats.some((c) => c.title === 'Hello, I am Sam'), 'Sam\'s chat is now among the admin\'s: ' + JSON.stringify(chats))
      await page.reload() // the real engine again
      await at.nav(page, 'Chat').click()
      await visible(at.message(page))
      check(await page.locator('.msg').count() === 0, 'The admin sees what Sam wrote')
    })

    if (!MOCK) await step('An answer that comes late, from before signing out, doesn\'t load the next person\'s page again', async () => {
      // halos_admin is signed in. One answer to the page's question is held back until Sam is.
      let late, held
      const got = new Promise((resolve) => (held = resolve))
      await page.route('**/api/overview', async (route) => {
        if (late) return route.continue()
        late = { route, response: await route.fetch() }
        held()
      })
      await got
      const as = async (name, password) => {
        await at.account(page).click()
        await at.signOut(page).click()
        await at.name(page).fill(name)
        await at.password(page).fill(password)
        await at.signIn(page).click()
        await at.password(page).waitFor({ state: 'hidden' }) // the sign-in page is gone
      }
      await as(USER.name, USER.password)
      await page.evaluate(() => { window.stayed = true })
      await late.route.fulfill({ response: late.response })
      await sleep(1500)
      check(await page.evaluate(() => window.stayed === true), 'The page loaded again for an answer from before the sign-out')
      await page.unroute('**/api/overview')
      await as('halos_admin', PASSWORD)
    })

    if (own) {
      const panel = (name) => page.locator('section').filter({ has: page.getByRole('heading', { level: 2, name, exact: true }) })
      const system = async () => {
        await at.name(page).fill('halos_admin')
        await at.password(page).fill(PASSWORD)
        await at.signIn(page).click()
        await page.goto(new URL('/#/settings', page.url()).href)
      }
      await step('Email that can\'t be sent is refused with a reason', async () => {
        await at.account(page).click()
        await at.signOut(page).click()
        await system()
        await at.setting_(page, 'Where alerts go').click()
        await panel('Alerts by email').getByRole('button', { name: 'Set up' }).click()
        await dialog(page).getByLabel('Your mail service').selectOption('gmail')
        await visible(dialog(page).getByLabel('App password'))
        await dialog(page).getByLabel('Your mail service').selectOption('other')
        await dialog(page).getByLabel('Mail server (SMTP)').fill('127.0.0.1')
        await dialog(page).getByLabel('Encryption').selectOption('none')
        await dialog(page).getByLabel('Port', { exact: true }).fill('1')
        await dialog(page).getByLabel('Send from').fill('halos@example.org')
        await at.dialogOk(page, 'Save and send a test').click()
        await visible(dialog(page).getByText(/didn't take the email/))
        await dialog(page).getByRole('button', { name: 'Cancel' }).click()
      })
      await step('Change the name of the machine, after reading what changes', async () => {
        await at.setting_(page, 'Network and address').click()
        await button(panel('Network'), 'Change name').click()
        await dialog(page).getByLabel('Name', { exact: true }).fill('attic')
        await visible(dialog(page).getByText('attic.local', { exact: true }))
        await shot('name')
        await at.dialogOk(page, 'Change name').click()
        await visible(panel('Network').getByText(/This machine is called/).filter({ hasText: 'attic' }))
      })
      await step('Change the address: the page moves there by itself', async () => {
        await at.setting_(page, 'Network and address').click()
        await panel('Network').getByRole('button', { name: 'Change enp1s0' }).click()
        await dialog(page).getByLabel('How this machine gets its address').selectOption('fixed')
        await dialog(page).getByLabel('Address', { exact: true }).fill('127.0.0.2/8')
        await at.dialogOk(page, 'Change').click()
        await page.waitForURL(/^http:\/\/127\.0\.0\.2:\d+\/#\/system\/network$/)
        await visible(at.signInTitle(page))
        await system()
        await at.setting_(page, 'Network and address').click()
        await visible(panel('Network').getByText(/127\.0\.0\.2\/8, fixed/))
      })
      await step('Combine two ports, go back, combine them again and keep them', async () => {
        const combine = async () => {
          await button(panel('Network'), 'Combine ports').click()
          await dialog(page).getByRole('radio', { name: /More total speed/ }).check()
          await shot('combine')
          await at.dialogOk(page, 'Combine').click()
          await visible(page.getByText('The new settings are in use. Keep them?'))
        }
        await combine()
        await button(panel('Network'), 'Go back').click()
        await button(panel('Network'), 'Combine ports').waitFor()
        await combine()
        await shot('keep')
        await button(panel('Network'), 'Keep').click()
        await visible(panel('Network').getByText(/enp1s0 and enp3s0 combined, for more total speed/))
        await visible(panel('Network').getByText('20 Gbit/s'))
        await shot('bond')
        await button(panel('Network'), 'Take apart bond0').click()
        await at.dialogOk(page, 'Take apart').click()
        await button(panel('Network'), 'Keep').click()
        await visible(button(panel('Network'), 'Change enp3s0'))
      })
    }

    if (own) {
      await own.stop()
      own = await startAll({ HALOS_FAKE_LIVE: 'install' })
      await step('Started to install halOS: that page comes first', async () => {
        await page.goto(own.base)
        await visible(at.title(page, 'Install halOS'))
        const install = button(page, 'Erase and install')
        await page.getByRole('radio', { name: /Pretend SSD/ }).check()
        check(await install.isDisabled(), 'Nothing may be erased before the box is ticked')
        await page.getByRole('checkbox', { name: /Erase everything/ }).check()
        check(await install.isDisabled(), 'Nothing may be erased without the code')
        await page.getByLabel(/Code on the machine/).fill('000000')
        await install.click()
        await visible(page.getByText(/isn't the code/))
        await page.getByLabel(/Code on the machine/).fill('123456')
        await shot('install')
        await install.click()
        await visible(page.getByRole('heading', { name: 'Installing halOS' }))
        await visible(page.getByRole('heading', { name: 'halOS is installed' }))
        await visible(page.getByText(/Take the USB drive out/))
        await visible(button(page, 'Restart'))
        await menu(page, 'Models')
        await visible(at.title(page, 'Models'))
        await page.reload()
        await visible(at.title(page, 'Models'))
      })
      await own.stop()
      own = await startAll({ HALOS_FAKE_LIVE: '1' })
      await step('Try halOS without a password, then choose one', async () => {
        await page.goto(own.base)
        await visible(at.title(page, 'Overview'))
        await visible(page.getByText(/everybody on your network can use/))
        await shot('try')
        const other = await (await browser.newContext()).newPage()
        await other.goto(own.base)
        await visible(at.title(other, 'Overview'))
        await button(page, 'Choose a password').click()
        await shot('try-password')
        await dialog(page).getByLabel('New password', { exact: true }).fill(PASSWORD)
        await dialog(page).getByLabel('New password again').fill(PASSWORD)
        await at.dialogOk(page, 'Save password').click()
        await page.getByText(/everybody on your network can use/).waitFor({ state: 'detached' })
        await visible(at.title(page, 'Overview'))
        await visible(at.signInTitle(other))
      })
    }

    check(!problems.length, 'The browser reported:\n' + problems.join('\n'))
    console.log('Every step passed.')
    code = 0
  } catch (e) {
    console.error('FAILED: ' + e.message)
    if (problems.length) console.error('The browser reported:\n' + problems.join('\n'))
    if (page) console.error('Picture: ' + await shot('failed'))
    if (page) console.error('The page, at ' + page.url() + ':\n' + (await page.locator('body').innerText().catch(() => '?')).slice(0, 2000))
    if (own) console.error('---- the last output of run.sh ----\n' + own.log())
  } finally {
    await browser?.close()
    await own?.stop()
  }
  process.exit(code)
}
if (require.main === module) main().catch((e) => { console.error('FAILED: ' + e.message); process.exit(1) })
module.exports = { startAll }
