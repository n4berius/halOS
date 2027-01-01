#!/usr/bin/env node
// Every page at the widths of a phone, with long names in it, on the stand-ins of dev/run.sh: folded and
// opened, and with each dialog. A new page or dialog is looked at by itself once its page is in PAGES.
//
//   node dev/phone_test.cjs
//   E2E_SHOTS=DIR      also keep a picture of everything that was looked at
//   PHONE_WIDTHS=360   only these widths; 700 and wider is looked at as with a mouse
//   PHONE_DARK=1       in the dark theme
//
// What it can find: faint text, a page wider than the phone, something cut off at its edge, text on top of other text,
// and text squeezed into a narrow column. It can't say whether a page looks good.
'use strict'
const { chromium } = require('playwright')
const { execFileSync } = require('child_process')
const fs = require('fs')
const os = require('os')
const path = require('path')
const { startAll } = require('./e2e.cjs')

const PASSWORD = 'correct horse battery'
const USER = { name: 'alexandra.longbottom-worthington', password: 'a long password of a user' }
// Android phones are 360 to 430 px wide in the browser. The narrowest and a common wide one.
const WIDTHS = (process.env.PHONE_WIDTHS || '360,412').split(',').map(Number)
const HEIGHT = 800
const SHOTS = process.env.E2E_SHOTS

// Repositories of dev/fake_hf.py whose names are as long as real ones.
const MODELS = ['johnlockejrr/Qwen3.8-Flash-Next-HGN', 'johnlockejrr/Qwen4-35B-A3B-loom', 'peonist-ai/halogen-qwen3.8-flash-next', 'peonist-ai/halogen-qwen3.8-27b-ht4']
const SEARCHED = 'qwen'
const PAGES = [
  'dashboard', 'chat', 'chat/sounds', 'chat/speech', 'chat/pictures', 'chat/3d', 'chat/artifacts', 'chat/memories', 'chat/comfyui', 'chat/agentworld', 'engines', 'engines/halogen/settings', 'engines/halogen/hardware', 'settings/chips', 'engines/halogen/loom',
  'engines/halogen/version', 'engines/halogen/log', 'models/get', 'models/get/llama', 'models/get/pictures', 'models/installed',
  'models/share',
  'models/downloads', 'storage', 'credentials/users', 'credentials/keys', 'credentials/tokens', 'credentials/limits',
  'credentials/huggingface', 'connect', 'connect/halos', 'connect/endpoints', 'connect/memories', 'connect/memories/codex', 'connect/memories/other', 'connect/web', 'settings/web', 'connect/docs', 'settings/docs', 'connect/claudecode', 'connect/homeassistant', 'connect/ollama', 'connect/opencode', 'connect/continue', 'connect/zed', 'connect/other',
  'reporting/engine', 'reporting/system', 'reporting/tokens', 'reporting/created', 'reporting/costs', 'reporting/prometheus', 'benchmarks/quality', 'benchmarks/speed',
  'system/general', 'system/updates', 'system/network', 'system/signin', 'system/alerts', 'system/backup', 'system/test', 'system/logs',
  'settings/appearance', 'settings/power', 'settings/folding', 'settings/machines', 'settings/https', 'settings/proxy', 'settings/ssh', 'settings/password',
  'machines', 'help', ...fs.readdirSync(path.join(__dirname, '../docs/help')).map((f) => 'help/' + f.replace(/\.md$/, '')),
]
const USER_PAGES = ['chat', 'chat/memories', 'connect', 'connect/halos', 'connect/endpoints', 'connect/memories', 'connect/web', 'access', 'help']
// Buttons that are not pressed in the search for dialogs: they leave the page, take the sign-in away, or
// put away what the other pages should show.
const LEAVE = /^(Sign out|Lock|Menu|Stop|Leave|Join another halOS|Dismiss|Load it|Install )/

/** Runs in the page: what is wrong with how it is laid out now. */
function faults() {
  const out = []
  const wide = document.documentElement.scrollWidth - innerWidth
  if (wide > 1) out.push(`the page is ${wide} px wider than the phone`)
  // An artifact that is open lies over the whole page.
  const root = document.querySelector('dialog[open]') ?? document.querySelector('.viewer') ?? document.body
  const say = (el) => {
    const t = (el.textContent || el.getAttribute('aria-label') || '').trim().replace(/\s+/g, ' ')
    return `<${el.tagName.toLowerCase()}${el.className && typeof el.className === 'string' ? ' class="' + el.className + '"' : ''}> “${t.slice(0, 60)}”`
  }
  // Kept for screen readers only, in one pixel.
  const unseen = (el) => { for (let p = el; p; p = p.parentElement) if (getComputedStyle(p).clipPath === 'inset(50%)') return true; return false }
  const hidden = (el) => unseen(el) || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || el.closest('.fall, [hidden], details:not([open]) > :not(summary)')
  // Things that lie over the page on purpose.
  const above = (el) => el.closest('.menu-pop, .pop, .clist, .toasts, .tip, .lost, .stick, .arrows.picked')
  // The nearest ancestor that cuts off or scrolls what sticks out of it, sideways.
  const holder = (from) => {
    for (let p = from; p && p !== document.body; p = p.parentElement) {
      const x = getComputedStyle(p).overflowX
      if (x !== 'visible') return [p, x]
    }
    return [null, 'visible']
  }
  const texts = []
  // Text that is hard to read on what is behind it (WCAG AA: 4.5 to 1, or 3 to 1 for large text).
  const rgba = (c) => { const n = c.match(/[\d.]+/g)?.map(Number); return n && c.startsWith('rgb') ? [n[0], n[1], n[2], n[3] ?? 1] : null }
  const behind = (el) => {
    const layers = []
    for (let p = el; p; p = p.parentElement) {
      const s = getComputedStyle(p)
      if (s.backgroundImage !== 'none' || Number(s.opacity) < 1) return null
      const c = rgba(s.backgroundColor)
      if (!c) return null
      if (c[3] > 0) layers.push(c)
      if (c[3] === 1) break
    }
    if (!layers.length || layers[layers.length - 1][3] < 1) layers.push(rgba(getComputedStyle(document.body).backgroundColor))
    return layers.reverse().reduce((under, c) => under.map((v, i) => i < 3 ? c[i] * c[3] + v * (1 - c[3]) : 1))
  }
  const light = (c) => { const [r, g, b] = c.slice(0, 3).map((v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4 }); return 0.2126 * r + 0.7152 * g + 0.0722 * b }
  const faint = (el) => {
    // A code block's heading lies over the dark block without being inside it.
    if (el.closest(':disabled, [aria-disabled="true"], .codeblock .r')) return
    const s = getComputedStyle(el), fg = rgba(s.color), bg = behind(el)
    if (!fg || !bg) return
    const [a, b] = [light(fg.map((v, i) => i < 3 ? v * fg[3] + bg[i] * (1 - fg[3]) : v)), light(bg)]
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
    const size = parseFloat(s.fontSize), large = size >= 24 || (size >= 18.6 && Number(s.fontWeight) >= 700)
    if (ratio < (large ? 3 : 4.5)) out.push(`hard to read (${ratio.toFixed(1)} to 1): ` + say(el))
  }
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const el = n.parentElement
    if (!n.textContent.trim() || el.closest('script, style, option, textarea') || hidden(el)) continue
    const range = document.createRange()
    range.selectNodeContents(n)
    let rects = [...range.getClientRects()].filter((r) => r.width > 1 && r.height > 1)
    if (rects.length) faint(el)
    const [box, how] = holder(el)
    if (box) {
      const b = box.getBoundingClientRect()
      if (how === 'hidden' && getComputedStyle(box).textOverflow !== 'ellipsis' && rects.some((r) => r.right > b.right + 2 && r.left < b.right)) out.push('cut off: ' + say(el))
      // What is scrolled out of sight can't lie on top of anything, such as the end of a title with "…".
      rects = rects.filter((r) => r.right > b.left && r.left < b.right && r.bottom > b.top && r.top < b.bottom)
        .map((r) => new DOMRect(Math.max(r.left, b.left), r.top, Math.min(r.right, b.right) - Math.max(r.left, b.left), r.height))
    } else if (rects.some((r) => r.right > innerWidth + 1)) out.push('past the edge: ' + say(el))
    if (!rects.length) continue
    const lines = new Set(rects.map((r) => Math.round(r.top))).size
    const own = Math.max(...rects.map((r) => r.right)) - Math.min(...rects.map((r) => r.left))
    if (lines >= 3 && own < 90) out.push(`squeezed into ${lines} lines of ${Math.round(own)} px: ` + say(el))
    if (!above(el)) texts.push({ el, rects })
  }
  for (let i = 0; i < texts.length; i++) for (let j = i + 1; j < texts.length; j++) {
    const a = texts[i], b = texts[j]
    // The menu bar and the header stay at the top while the page scrolls under them.
    if (a.el.closest('.nav, .head') !== b.el.closest('.nav, .head') && (a.el.closest('.nav, .head') || b.el.closest('.nav, .head'))) continue
    const hit = a.rects.some((r) => b.rects.some((s) => Math.min(r.right, s.right) - Math.max(r.left, s.left) > 2 && Math.min(r.bottom, s.bottom) - Math.max(r.top, s.top) > 0.4 * Math.min(r.height, s.height)))
    if (hit) out.push('on top of each other: ' + say(a.el) + ' and ' + say(b.el))
  }
  // A popup covers the page: its background is solid, and its text has room around it.
  for (const d of document.querySelectorAll('dialog[open]')) {
    const s = getComputedStyle(d)
    if (s.backgroundColor === 'rgba(0, 0, 0, 0)') out.push('see-through popup: ' + say(d))
    if (d.matches('.pn') && parseFloat(s.paddingLeft) < 10) out.push('no room around the text of the popup: ' + say(d))
  }
  for (const el of root.querySelectorAll('button, a.b, input, select, .ch, .seg')) {
    if (hidden(el) || above(el)) continue
    const r = el.getBoundingClientRect()
    if (!r.width) continue
    if (el.matches('button, a.b, .ch') && el.scrollWidth > el.clientWidth + 2 && el.clientWidth > 0 && getComputedStyle(el).overflowX === 'visible') out.push('text sticks out of: ' + say(el))
    if (!holder(el.parentElement)[0] && r.right > innerWidth + 1) out.push('past the edge: ' + say(el))
    if (el.matches('.seg') && el.scrollWidth > el.clientWidth + 2) out.push('cut off: ' + say(el))
  }
  return [...new Set(out)]
}

const found = new Map() // fault -> where it was seen
let looked = 0

async function look(page, where) {
  await page.waitForTimeout(150)
  const dialog = await page.locator('dialog[open]').count()
  looked++
  const all = await page.evaluate(faults)
  for (const f of all) found.set(f, [...(found.get(f) ?? []), where])
  // Said as it is found, so that a run that is cut short has not been for nothing.
  for (const f of all) if (found.get(f).length === 1) console.log(`  ${where}: ${f}`)
  if (SHOTS) {
    fs.mkdirSync(SHOTS, { recursive: true })
    await page.screenshot({ path: path.join(SHOTS, where.replace(/[^a-z0-9]+/gi, '-') + (all.length ? '-BAD' : '') + '.png'), fullPage: !dialog })
  }
}

async function visit(page, base, to) {
  await page.goto('about:blank')
  await page.goto(base + '/#/' + to)
  await page.locator('h1').first().waitFor()
  await page.waitForLoadState('networkidle', { timeout: 5000 }).catch(() => {})
  await page.waitForTimeout(250)
}

/** Opens everything that folds, also what appears only once its parent is open. */
async function unfold(page) {
  for (let round = 0; round < 3; round++) {
    const closed = page.locator('main button[aria-expanded="false"]:not(.head *)')
    const n = await closed.count()
    if (!n) break
    // From the last, so that the ones before keep their place in the list.
    for (let i = n - 1; i >= 0; i--) await closed.nth(i).click({ timeout: 1000 }).catch(() => {})
    await page.waitForTimeout(300)
  }
  await page.evaluate(() => document.querySelectorAll('main details').forEach((d) => { d.open = true }))
}

/** Presses every button of a page, one after the other, and looks at the dialog or form that it opens. */
async function dialogs(page, base, to, where, seen, atEveryWidth) {
  const buttons = 'main button:not([role="switch"]):not([aria-expanded]):not([aria-pressed]):not(:disabled):not(.head *)'
  await visit(page, base, to)
  await unfold(page)
  const names = await page.locator(buttons).evaluateAll((all) => all.map((b) => b.getAttribute('aria-label') || b.textContent.trim()))
  // Rows of a list have the same buttons; one of each is enough.
  const kinds = new Set()
  for (let i = 0; i < names.length; i++) {
    const kind = names[i].replace(/ (of|to|for) .*| [\w.-]*[-/.\d][\w.-]*.*/, '')
    if (LEAVE.test(names[i]) || kinds.has(kind)) continue
    kinds.add(kind)
    await visit(page, base, to)
    await unfold(page)
    const before = await page.locator('main form').count()
    await page.locator(buttons).nth(i).click({ timeout: 2000 }).catch(() => {})
    await page.waitForTimeout(400)
    const dialog = page.locator('dialog[open]')
    if (await dialog.count()) {
      const title = (await dialog.locator('h2').first().innerText().catch(() => kind)).trim()
      seen.push(title)
      await atEveryWidth(`${where}, dialog “${title}”`, (w) => look(page, w))
    } else if (await page.locator('main form').count() > before) await atEveryWidth(`${where}, after “${kind}”`, (w) => look(page, w))
  }
}

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-phone-'))
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }))
  execFileSync('python3', ['-c', 'import sys; sys.path.insert(0, sys.argv[1]); import shares_test; shares_test.fill(sys.argv[2])', __dirname, path.join(dir, 'nas')], { env: { ...process.env, PYTHONDONTWRITEBYTECODE: '1' } })
  const own = await startAll({ FAKE_SHARES: dir, FAKE_HF_RATE: '0', HALOS_DEV_DIR: path.join(dir, 'state') })
  const base = own.base
  let browser, code = 1
  const problems = []
  try {
    // A pretend microphone, for the bar that talking shows.
    browser = await chromium.launch({ args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] })
    // Wider than a phone, it is looked at as with a mouse: PHONE_WIDTHS=1024,1440.
    const touch = WIDTHS[0] < 700
    const context = await browser.newContext({ viewport: { width: WIDTHS[0], height: HEIGHT }, hasTouch: touch, isMobile: touch, colorScheme: process.env.PHONE_DARK ? 'dark' : 'light' })
    const page = await context.newPage()
    page.setDefaultTimeout(15000)
    page.on('pageerror', (e) => problems.push(e.message))
    const atEveryWidth = async (where, run) => {
      for (const width of WIDTHS) {
        await page.setViewportSize({ width, height: HEIGHT })
        await run(`${where} at ${width}`)
      }
      await page.setViewportSize({ width: WIDTHS[0], height: HEIGHT })
    }
    const api = async (method, to, data) => {
      const r = await page.request.fetch(base + '/api' + to, { method, headers: { 'X-Halos': '1' }, ...(data && { data }) })
      const answer = await r.json().catch(() => ({}))
      if (!r.ok()) throw new Error(`${method} /api${to} answered ${r.status()}: ${answer.error}`)
      return answer
    }
    const until = async (what, test) => {
      for (const end = Date.now() + 90000; Date.now() < end; await page.waitForTimeout(500)) if (await test()) return
      throw new Error('Waited for ' + what)
    }

    console.log('The first setup')
    await page.goto(base)
    await page.getByRole('heading', { name: 'Welcome to halOS' }).waitFor()
    await atEveryWidth('first setup', (where) => look(page, where))
    await api('POST', '/setup', { password: PASSWORD })
    await visit(page, base, 'dashboard')
    await atEveryWidth('the tour', (where) => look(page, where))
    await api('POST', '/tour/done', {})
    console.log('Pages of an empty machine')
    for (const to of ['dashboard', 'chat', 'models/installed', 'models/downloads', 'credentials/keys', 'chat/comfyui']) {
      await visit(page, base, to)
      await atEveryWidth('empty ' + to, (where) => look(page, where))
    }

    console.log('Filling halOS with models, people and keys that have long names')
    // Before the list of models: one of them asks for access.
    await api('PUT', '/settings', { hf_token: 'hf_test' })
    for (const repo of MODELS) {
      await api('POST', '/models/accept', { repo })
      const info = await api('GET', '/models/repo?source=huggingface&repo=' + encodeURIComponent(repo))
      await api('POST', '/models/download', { source: 'huggingface', repo, files: info.variants[0].files })
    }
    const overview = () => api('GET', '/overview')
    await until('the downloads', async () => (await overview()).jobs.every((j) => j.state !== 'running'))
    const installed = (await api('GET', '/models')).installed
    // An adapter with a long name, on the model that takes one.
    const takes = installed.find((m) => m.repo === 'peonist-ai/halogen-qwen3.8-27b-ht4').id
    await api('POST', '/adapters', { model: takes, repo: 'halos-test/Qwen3.8-27B-pirate-talk-lora', path: '' })
    await until('the adapter', async () => (await api('GET', '/adapters')).adapters.length > 0)
    const [adapter] = (await api('GET', '/adapters')).adapters
    await api('PUT', '/adapters/' + encodeURIComponent(adapter.id), { model: takes, on: true })
    await api('POST', '/engines/halogen/use', { model: installed.find((m) => m.kind === 'main').id })
    await until('the engine', async () => (await overview()).engines.find((e) => e.id === 'halogen').state === 'running')
    // A second engine that is installed and not running, so that it can be uninstalled.
    await api('POST', '/engines/llama/install', {})
    await until('the second engine', async () => (await overview()).engines.find((e) => e.id === 'llama').installed)
    // ComfyUI, running, with custom nodes whose folders have long names.
    await api('POST', '/comfyui/install', { agreed: true })
    await until('ComfyUI', async () => (await api('GET', '/comfyui')).installed)
    for (const node of ['ComfyUI-VideoHelperSuite', 'comfyui_' + 'a_very_long_custom_node_name_'.repeat(3)]) fs.mkdirSync(path.join(dir, 'state/models/_comfyui/custom_nodes', node), { recursive: true })
    await api('POST', '/comfyui/start', {})
    await until('ComfyUI to answer', async () => (await api('GET', '/comfyui')).state === 'ready')
    // Settings saved under a long name, with a variable whose value has no place to break. And a start
    // with such a value that doesn't work, so that the pages show what halOS did about it.
    const config = (await api('GET', '/engines/halogen')).config
    const unbroken = 'token_embd.weight=CPU,blk.' + 'x'.repeat(60)
    await api('POST', '/engines/halogen/saves', { name: 'Long conversations on the living room computer, for the kids', config: { ...config, extra: { HALOGEN_ROPE_YARN: unbroken } } })
    await api('PUT', '/engines/halogen/config', { ...config, extra: { HALOGEN_AGENT_GUARD: unbroken } })
    await until('the way back', async () => { const o = await overview(); return o.failed_start && o.engines.find((e) => e.id === 'halogen').state === 'running' })
    await api('POST', '/users', { ...USER, role: 'user' })
    const invite = await api('POST', '/invites', { label: 'Grandma_who_has_a_long_name_without_any_spaces_in_it', preset: 'Standard', days: 7 })
    await api('POST', '/keys', { name: 'Open WebUI on the living room computer', kind: 'user', limit: { tokens: 20000000, every: 'month' } })
    await api('POST', '/keys', { name: 'prometheus-and-grafana-on-the-home-server', kind: 'service', scope: 'metrics' })
    // Web search on, with a key that has used it, so its table has a long name in it.
    await api('PUT', '/websearch', { on: true, source: 'brave', key: 'a-key', searches_day: 100, pages_day: 300, searches_month: 1000 })
    await api('POST', '/keys', { name: 'research-agent-on-the-office-laptop-that-reads-everything', kind: 'user', web: true })
    // Library docs on, with a key, and one that didn't arrive, under a long name.
    await api('PUT', '/docs', { on: true, limit_gb: 1, weekly: false })
    await api('POST', '/keys', { name: 'coding-agent-on-the-office-laptop-that-looks-up-docs', kind: 'user', docs: true })
    await api('POST', '/docs/libraries', { from: 'github', what: 'an-organisation-with-a-long-name/' + 'a-library-with-a-very-long-name-'.repeat(2) })
    await api('POST', '/memories', { title: 'Where the Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2 weights came from', project: 'a-project-with-a-very-long-name-and-no-spaces-in-it', text: 'https://huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2/tree/main' })
    await api('PUT', '/shares', { kind: 'smb', server: 'nas', folder: 'llm', user: 'tester', password: 'secret', write: true })
    await api('PUT', '/costs', { ...await api('GET', '/costs').then(({ currency, per_dollar, per_kwh, extra_watts, paid, prices }) => ({ currency, per_dollar, per_kwh, extra_watts, paid, prices })), per_kwh: 0.14, paid: 2499 })
    await api('PUT', '/switching', { on: true, admins_only: false, keep: 5, off: {} })
    // A second model beside the first, on the Engines page.
    const second = (await api('GET', '/second')).choices.filter((c) => c.fits)
    const chat1 = (await api('GET', '/engines/halogen')).config.model
    const other = second.find((c) => c.model !== chat1)
    if (other) await api('PUT', '/second', { engine: other.engine, model: other.model, context: other.contexts[0] })
    await api('PUT', '/pool', { on: true })
    await api('POST', '/artifacts', { text: '# Notes on huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2\n\nhttps://huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2/tree/main' })
    // One answer in the chat, with a long word in the question.
    await visit(page, base, 'chat')
    await page.getByLabel('Your message').fill('What is in huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2?')
    await page.getByRole('button', { name: 'Send' }).click()
    await page.locator('.msg.bot').last().getByText(/tokens per second/).waitFor({ timeout: 60000 })
    await atEveryWidth('a chat with an answer', (where) => look(page, where))
    await page.getByRole('button', { name: 'Context and speed' }).click()
    await atEveryWidth('a chat, how full the context is', (where) => look(page, where))
    await page.keyboard.press('Escape')
    // Files that wait to be sent, with long names, and then sent.
    const name = 'Quarterly_report_of_the_whole_group_final_version_2_reviewed_and_signed.txt'
    await page.getByLabel('Files to attach').setInputFiles({ name, mimeType: 'text/plain', buffer: Buffer.from('Two lemons') })
    await page.getByRole('button', { name: 'Remove ' + name }).waitFor()
    await atEveryWidth('a chat with a file that waits', (where) => look(page, where))
    await page.getByLabel('Your message').fill('What is on the list?')
    await page.getByRole('button', { name: 'Send' }).click()
    await page.locator('.msg.bot').nth(1).getByText(/tokens per second/).waitFor({ timeout: 60000 })
    await atEveryWidth('a chat with a file that was sent', (where) => look(page, where))
    // Talking with the model: first without the speech models.
    await page.getByRole('button', { name: 'Talk with the model' }).click()
    await page.getByText('Live voice needs two small speech models').waitFor()
    await atEveryWidth('talking, the speech models are missing', (where) => look(page, where))
    await page.getByRole('button', { name: 'Not now' }).click()
    // Speech and words, which stay on their page only until it is left.
    await api('POST', '/models/accept', { repo: 'terms:Supertone/supertonic-3' })
    for (const id of ['supertonic-3', 'parakeet-tdt-0.6b-v3', 'qwen3-asr-1.7b']) await api('POST', '/audio/' + id + '/download')
    await until('the speech models', async () => (await overview()).audio.length === 3)
    await visit(page, base, 'chat')
    await page.getByRole('button', { name: 'Talk with the model' }).click()
    await page.locator('.voicebar b').getByText('Listening').waitFor()
    await atEveryWidth('talking, listening', (where) => look(page, where))
    await page.getByRole('button', { name: 'End' }).click()
    await visit(page, base, 'chat/speech')
    await page.getByLabel('Text', { exact: true }).fill('Read me huggingface.co/johnlockejrr/Qwen3.8-Flash-Next-HGN-Uncensored-Heretic-v2')
    await page.getByRole('button', { name: 'Read aloud' }).click()
    await page.locator('audio').first().waitFor({ timeout: 60000 })
    await page.locator('input[type=file]').setInputFiles({ name: 'minutes-of-the-quarterly-meeting-of-the-gardening-society-2026.wav', mimeType: 'audio/wav', buffer: Buffer.from('RIFF\0\0\0\0WAVE') })
    await page.getByRole('button', { name: 'Write it down' }).click()
    await page.getByRole('button', { name: 'Copy' }).waitFor({ timeout: 60000 })
    await atEveryWidth('speech and words', (where) => look(page, where))

    // A voice package in place of the chat model, with a copied voice under a long name, and the
    // dialog that adds one.
    const chatting = (await api('GET', '/engines/halogen')).config.model
    const speaks = async () => (await api('GET', '/models')).recommended.find((m) => m.makes === 'Read aloud')
    await until('the voice package', speaks)
    const vox = (await speaks()).id
    await api('POST', '/models/download', { catalog: vox })
    await until('the download of the voice package', async () => (await overview()).jobs.every((j) => j.state !== 'running'))
    await api('POST', '/engines/halogen/use', { model: vox })
    await until('the voice package to run', async () => (await overview()).makers.some((m) => m.clones))
    const wav = Buffer.alloc(44 + 32000 * 6)
    wav.write('RIFF'); wav.writeUInt32LE(wav.length - 8, 4); wav.write('WAVEfmt ', 8); wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22)
    wav.writeUInt32LE(16000, 24); wav.writeUInt32LE(32000, 28); wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write('data', 36); wav.writeUInt32LE(wav.length - 44, 40)
    await api('POST', '/voices', { name: 'Grandma_Longbottom_Worthington_at_home', words: '', allowed: true, sound: wav.toString('base64') })
    await visit(page, base, 'dashboard')
    await visit(page, base, 'chat/speech')
    await page.getByRole('button', { name: 'Play recording of Grandma_Longbottom_Worthington_at_home' }).click()
    await page.getByRole('combobox', { name: 'Voice', exact: true }).selectOption({ label: 'Grandma_Longbottom_Worthington_at_home' })
    await atEveryWidth('a copied voice', (where) => look(page, where))
    await page.getByRole('button', { name: 'Add a voice' }).click()
    const dialog = page.getByRole('dialog', { name: 'Add a voice' })
    await dialog.locator('input[type=file]').setInputFiles({ name: 'grandma-at-her-ninetieth-birthday-party-in-the-garden-2026.wav', mimeType: 'audio/wav', buffer: wav })
    await dialog.getByText('6 seconds').waitFor()
    await atEveryWidth('adding a voice', (where) => look(page, where, true))
    await dialog.getByLabel('Name').fill('Grandpa')
    await dialog.getByRole('checkbox').check()
    await dialog.getByRole('button', { name: 'Save voice' }).click()
    await page.getByRole('button', { name: 'Remove Grandpa' }).waitFor()
    await api('POST', '/engines/halogen/use', { model: chatting })
    await until('the chat model again', async () => { const e = (await overview()).engines.find((x) => x.id === 'halogen'); return e.state === 'running' && !(await overview()).makers.some((m) => m.clones) })

    // Two of the packages that make 3D models. The third stays, so that its download can be looked at.
    const threed = () => api('GET', '/models').then((m) => m.recommended.filter((x) => x.makes === '3D models'))
    await until('the 3D packages', async () => (await threed()).length === 3)
    const mesh = (await threed()).filter((m) => m.name !== 'TRELLIS.2')
    for (const m of mesh) {
      await api('POST', '/models/accept', { repo: 'terms:' + m.terms })
      await api('POST', '/models/download', { catalog: m.id })
    }
    await until('the 3D downloads', async () => (await overview()).jobs.every((j) => j.state !== 'running'))

    const seen = []
    for (const to of PAGES) {
      console.log(to)
      await visit(page, base, to)
      await atEveryWidth(to, (where) => look(page, where))
      await unfold(page)
      await atEveryWidth(to + ' opened', (where) => look(page, where))
      if (!to.startsWith('help')) await dialogs(page, base, to, to, seen, atEveryWidth)
    }

    console.log('An artifact that is open')
    await visit(page, base, 'chat/artifacts')
    await page.locator('.tile').first().click()
    await page.locator('.viewer .md, .viewer .shown p').first().waitFor()
    await atEveryWidth('chat/artifacts, one open', (where) => look(page, where))

    console.log('3D models: one loaded, one made and turned, and several pictures asked for')
    const chat = (await api('GET', '/engines/halogen')).config.model
    for (const m of mesh) {
      await api('POST', '/engines/halogen/use', { model: m.id })
      await until('the 3D model maker', async () => (await overview()).engines.find((e) => e.id === 'halogen').state === 'running')
      await visit(page, base, 'chat/3d')
      await page.getByRole('button', { name: /^Go back to chat/ }).waitFor()
      const files = page.locator('main input[type=file]')
      const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4//8/AAX+Av4N70a4AAAAAElFTkSuQmCC', 'base64')
      for (let i = 0; i < await files.count(); i++) await files.nth(i).setInputFiles({ name: 'grandmothers_favourite_rocking_chair_from_the_attic_photographed_in_2026.png', mimeType: 'image/png', buffer: png })
      await page.getByRole('button', { name: 'Make 3D model' }).click()
      await page.getByText('Drag to turn it.').waitFor({ timeout: 60000 })
      await page.locator('.turn3d canvas').waitFor()
      await atEveryWidth('chat/3d, one made with ' + m.name, (where) => look(page, where))
    }
    await visit(page, base, 'chat/artifacts')
    await page.getByLabel('Show').selectOption('mesh')
    await page.locator('.tile').first().click()
    await page.getByText('Drag to turn it.').waitFor({ timeout: 60000 })
    await atEveryWidth('chat/artifacts, a 3D model open', (where) => look(page, where))
    await visit(page, base, 'reporting/created')
    await page.getByText('By model').waitFor()
    await atEveryWidth('reporting/created, with numbers', (where) => look(page, where))
    await api('POST', '/engines/halogen/use', { model: chat })
    await until('the chat model again', async () => (await overview()).engines.find((e) => e.id === 'halogen').state === 'running')

    console.log('A search for models, the menu and what the buttons at the top open')
    await visit(page, base, 'models/get')
    await page.getByRole('searchbox').fill(SEARCHED)
    await page.getByRole('button', { name: 'Search', exact: true }).click()
    await page.getByRole('button', { name: /^See versions|^Other versions/ }).first().waitFor()
    await unfold(page)
    await atEveryWidth('models/get, a search', (where) => look(page, where))
    await page.getByRole('button', { name: 'Model', exact: true }).click()
    await unfold(page)
    await atEveryWidth('models/get, a search by model', (where) => look(page, where))
    // A wide screen has the filters open already.
    if (touch) {
      await page.getByRole('button', { name: /^Filters/ }).click()
      await atEveryWidth('models/get, the filters', (where) => look(page, where))
    }
    // Folding rows have to hold their names on a wide screen too: once, two styles of the same name squeezed them.
    console.log('The model lists on a wide screen')
    await page.setViewportSize({ width: 2000, height: HEIGHT })
    for (const to of ['models/get', 'models/installed']) {
      await visit(page, base, to)
      await unfold(page)
      await look(page, to + ' on a wide screen')
    }
    await visit(page, base, 'models/get')
    await page.getByRole('button', { name: 'Model', exact: true }).click()
    await unfold(page)
    await look(page, 'models by model on a wide screen')
    await page.setViewportSize({ width: WIDTHS[0], height: HEIGHT })
    await visit(page, base, 'dashboard')
    const openMenu = async () => { if (touch) await page.getByRole('button', { name: 'Menu' }).click() }
    await openMenu()
    await atEveryWidth('the menu', (where) => look(page, where))
    await visit(page, base, 'dashboard')
    await openMenu()
    await page.getByRole('button', { name: 'Account', exact: true }).click()
    await atEveryWidth('the menu at the foot of the sidebar', (where) => look(page, where))
    for (const name of ['Jobs', 'Alerts']) {
      await visit(page, base, 'dashboard')
      await page.locator('.head').getByRole('button', { name: new RegExp('^' + name) }).click()
      await atEveryWidth(name + ' at the top', (where) => look(page, where))
    }

    console.log('A user who is not an admin, and the sign-in page')
    await api('POST', '/logout', {})
    await visit(page, base, '').catch(() => {})
    await page.getByRole('heading', { name: 'Sign in' }).waitFor()
    await atEveryWidth('sign in', (where) => look(page, where))
    await visit(page, base, 'invite/' + invite.code).catch(() => {})
    await page.getByRole('heading', { name: 'You’re invited' }).waitFor()
    await atEveryWidth('an invite link', (where) => look(page, where))
    await api('POST', '/login', USER)
    for (const to of USER_PAGES) {
      await visit(page, base, to)
      await unfold(page)
      await atEveryWidth('user ' + to, (where) => look(page, where))
      if (to !== 'help') await dialogs(page, base, to, 'user ' + to, seen, atEveryWidth)
    }

    console.log(`Looked at ${looked} states, with these dialogs: ${[...new Set(seen)].join('; ')}`)
    if (problems.length) throw new Error('The browser reported:\n' + [...new Set(problems)].join('\n'))
    if (found.size) throw new Error(`${found.size} things don't fit on a phone:\n` + [...found].map(([f, at]) => `- ${f}\n    ${at.slice(0, 3).join(', ')}${at.length > 3 ? ` and ${at.length - 3} more` : ''}`).join('\n'))
    console.log('Everything fits.')
    code = 0
  } catch (e) {
    console.error('FAILED: ' + e.message)
  } finally {
    await browser?.close()
    await own.stop()
  }
  process.exit(code)
}
main().catch((e) => { console.error('FAILED: ' + e.message); process.exit(1) })
