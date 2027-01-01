#!/usr/bin/env node
// Talking with the model, on the stand-ins of dev/run.sh, in a browser whose microphone plays a file.
//
//   node dev/voice_test.cjs
//
// The file is a burst of something like speech, then quiet, over and over: a message, and later the
// next one, which comes while the answer is still being read.
'use strict'
const { chromium } = require('playwright')
const fs = require('fs')
const os = require('os')
const path = require('path')
const { startAll } = require('./e2e.cjs')

const PASSWORD = 'correct horse battery'
const REPO = 'peonist-ai/halogen-qwen3.8-27b-ht4'
const RATE = 16000
const check = (ok, what) => { if (!ok) throw new Error(what) }

/** 1.5 s of a voice-like hum with syllables, then 6.5 s of nothing. */
function recording(file) {
  const samples = RATE * 8
  const wav = Buffer.alloc(44 + samples * 2)
  wav.write('RIFF'); wav.writeUInt32LE(wav.length - 8, 4); wav.write('WAVEfmt ', 8); wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22)
  wav.writeUInt32LE(RATE, 24); wav.writeUInt32LE(RATE * 2, 28); wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write('data', 36); wav.writeUInt32LE(samples * 2, 40)
  for (let i = RATE; i < RATE * 2.5; i++) {
    const t = i / RATE
    const voice = [150, 300, 450, 700, 1200].reduce((sum, f, n) => sum + Math.sin(2 * Math.PI * f * t) / (n + 1), 0)
    wav.writeInt16LE(Math.round(9000 * voice * (0.6 + 0.4 * Math.sin(2 * Math.PI * 4 * t))), 44 + i * 2)
  }
  fs.writeFileSync(file, wav)
}

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-voice-'))
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'said.wav')
  recording(file)
  const own = await startAll({ FAKE_HF_RATE: '0', HALOS_DEV_DIR: path.join(dir, 'state'), FAKE_SOUND_S: '0' })
  const base = own.base
  let browser, page, code = 1
  const problems = []
  try {
    browser = await chromium.launch({ args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--use-file-for-fake-audio-capture=' + file] })
    const context = await browser.newContext({ viewport: { width: 390, height: 800 }, permissions: ['microphone'] })
    page = await context.newPage()
    page.setDefaultTimeout(60000)
    page.on('pageerror', (e) => problems.push(e.message))
    // How often a sound was stopped before its end.
    await page.addInitScript(() => {
      window.cut = 0
      const pause = HTMLMediaElement.prototype.pause
      HTMLMediaElement.prototype.pause = function () { if (!this.paused && !this.ended) window.cut++; return pause.call(this) }
    })
    const api = async (method, to, data) => {
      const r = await page.request.fetch(base + '/api' + to, { method, headers: { 'X-Halos': '1' }, ...(data && { data }) })
      const answer = await r.json().catch(() => ({}))
      if (!r.ok()) throw new Error(`${method} /api${to} answered ${r.status()}: ${answer.error}`)
      return answer
    }
    const until = async (what, test) => {
      for (const end = Date.now() + 90000; Date.now() < end; await page.waitForTimeout(300)) if (await test()) return
      throw new Error('Waited for ' + what)
    }
    const button = (name) => page.getByRole('button', { name, exact: true })
    const said = () => page.locator('.msg.user').count()
    const state = (word) => page.locator('.voicebar b').getByText(word, { exact: true }).waitFor()

    await page.goto(base)
    await page.getByRole('heading', { name: 'Welcome to halOS' }).waitFor()
    await api('POST', '/setup', { password: PASSWORD })
    await api('POST', '/tour/done', {})
    await api('PUT', '/settings', { hf_token: 'hf_test' })
    await api('POST', '/models/accept', { repo: REPO })
    const info = await api('GET', '/models/repo?source=huggingface&repo=' + encodeURIComponent(REPO))
    await api('POST', '/models/download', { source: 'huggingface', repo: REPO, files: info.variants[0].files })
    const overview = () => api('GET', '/overview')
    await until('the download', async () => (await overview()).jobs.every((j) => j.state !== 'running'))
    await api('POST', '/engines/halogen/use', { model: (await api('GET', '/models')).installed.find((m) => m.kind === 'main').id })
    await until('the engine', async () => (await overview()).engines.find((e) => e.id === 'halogen').state === 'running')

    console.log('Without the speech models, the microphone offers them')
    await page.goto(base + '/#/chat')
    await page.reload()
    await button('Talk with the model').click()
    await page.getByText('Live voice needs two small speech models').waitFor()
    await button('Download both').click()
    await page.getByRole('checkbox').check()
    await page.getByRole('button', { name: /^Accept and download/ }).click()
    await page.getByText('Live voice is ready').waitFor()

    console.log('Something is said, written down, answered and read aloud')
    const asked = []
    page.on('request', (r) => { if (/\/v1\/(audio|chat)/.test(r.url())) asked.push({ to: new URL(r.url()).pathname, body: r.postData() }) })
    await button('Start talking').click()
    await state('Listening')
    await until('what was said to be in the chat', async () => await said() >= 1)
    check((await page.locator('.msg.user').first().innerText()).includes('These are the words'), 'the message is what was written down')
    await state('Answering')
    await until('the answer to be read', async () => asked.some((a) => a.to === '/v1/audio/speech'))
    const chat = JSON.parse(asked.find((a) => a.to === '/v1/chat/completions').body)
    check(chat.messages[0].role === 'system' && chat.chat_template_kwargs.enable_thinking === false, 'a spoken answer is asked for without thinking')

    // Answering has the most buttons: they have to fit the narrowest phone, and not lie on each other.
    await page.setViewportSize({ width: 360, height: 800 })
    await state('Answering')
    const boxes = await page.locator('.voicebar button').evaluateAll((all) => all.map((b) => b.getBoundingClientRect().toJSON()))
    check(boxes.every((a, i) => a.left >= 0 && a.right <= 360 && boxes.slice(i + 1).every((b) => a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top)), 'the buttons fit a narrow phone')
    if (process.env.E2E_SHOTS) await page.screenshot({ path: path.join(process.env.E2E_SHOTS, 'talking-answering-at-360.png') })

    console.log('Talking over the answer stops it, and is the next message')
    await until('a second message', async () => await said() >= 2)
    check(await page.evaluate(() => window.cut) >= 1, 'the answer that was being read stopped')

    console.log('Both speech models stay, and nothing is kept under Artifacts')
    check((await api('GET', '/artifacts')).items.length === 0, 'a conversation is kept as the chat only')

    console.log('End brings the message box back')
    await button('End').click()
    await page.getByLabel('Your message').waitFor()
    await page.waitForTimeout(1000)
    const after = asked.length
    await page.waitForTimeout(9000)
    check(asked.length === after, 'nothing is asked after End: ' + asked.slice(after).map((a) => a.to))
    check(await page.locator('.msg.user').count() >= 2, 'the conversation stays in the chat')

    check(!problems.length, 'The browser reported:\n' + problems.join('\n'))
    console.log('Talking works.')
    code = 0
  } catch (e) {
    console.error('FAILED: ' + e.message)
    if (problems.length) console.error('The browser reported:\n' + problems.join('\n'))
    if (page) { fs.mkdirSync('/tmp/halos-e2e', { recursive: true }); await page.screenshot({ path: '/tmp/halos-e2e/voice.png' }).catch(() => {}) }
    console.error('---- the last output of run.sh ----\n' + own.log())
  } finally {
    await browser?.close()
    await own.stop()
  }
  process.exit(code)
}
main().catch((e) => { console.error('FAILED: ' + e.message); process.exit(1) })
