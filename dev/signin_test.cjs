#!/usr/bin/env node
// Passkeys and authenticator codes in a real browser, with a virtual security key and a certificate made here.
//
//   node dev/signin_test.cjs         E2E_SHOTS=DIR keeps a picture after every step
'use strict'
const { execFileSync, spawn } = require('child_process')
const crypto = require('crypto')
const fs = require('fs')
const net = require('net')
const os = require('os')
const path = require('path')

// The name exists only here, so no proxy may be asked for it.
for (const k of Object.keys(process.env)) if (/proxy/i.test(k)) delete process.env[k]
const { chromium } = require('playwright')

const PASSWORD = 'correct horse battery'
const SITE = 'halos.example.org'
const freePort = () => new Promise((resolve) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)) }) })
const check = (ok, text) => { if (!ok) throw new Error(text) }

// A second opinion on the codes, apart from halOS's own.
function codeFor(base32, steps = 0) {
  const bits = [...base32].map((c) => 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(c).toString(2).padStart(5, '0')).join('')
  const at = Buffer.alloc(8)
  at.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000) + steps))
  const h = crypto.createHmac('sha1', Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)))).update(at).digest()
  return String((h.readUInt32BE(h[19] & 15) & 0x7fffffff) % 1e6).padStart(6, '0')
}

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-signin-'))
  const secure = path.join(dir, 'state')
  fs.mkdirSync(secure, { recursive: true })
  const pem = (f) => path.join(dir, f)
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-days', '30', '-subj', '/CN=' + SITE, '-addext', 'subjectAltName=DNS:' + SITE, '-keyout', pem('key.pem'), '-out', pem('cert.pem')], { stdio: 'ignore' })
  const https = (certified) => fs.writeFileSync(path.join(secure, 'https.json'), JSON.stringify({ name: certified, certified, certificate: fs.readFileSync(pem('cert.pem'), 'utf8'), key: fs.readFileSync(pem('key.pem'), 'utf8') }))
  const mainFile = path.join(secure, 'admin-factors.json')
  const [port, tls, hf] = [await freePort(), await freePort(), await freePort()]
  const lines = []
  let p
  const start = () => new Promise((resolve, reject) => {
    p = spawn(path.join(__dirname, 'run.sh'), { env: { ...process.env, HALOS_DEV_DIR: dir, HALOS_LISTEN: '127.0.0.1:' + port, HALOS_LISTEN_TLS: '127.0.0.1:' + tls, FAKE_HF_PORT: String(hf) } })
    const read = (d) => { lines.push(String(d)); if (String(d).includes('run.sh: ready at ')) resolve() }
    p.stdout.on('data', read)
    p.stderr.on('data', read)
    p.on('exit', (code) => reject(new Error('run.sh stopped: ' + code)))
  })
  const stop = () => new Promise((resolve) => { if (!p || p.exitCode !== null) return resolve(); p.on('exit', resolve); p.kill('SIGTERM') })

  const plain = 'http://127.0.0.1:' + port, safe = `https://${SITE}:${tls}`
  let browser, page, n = 0, code = 1
  const problems = []
  const step = async (name, run) => {
    console.log(String(++n).padStart(3) + '. ' + name)
    await run()
    if (process.env.E2E_SHOTS) { fs.mkdirSync(process.env.E2E_SHOTS, { recursive: true }); await page.screenshot({ path: path.join(process.env.E2E_SHOTS, String(n).padStart(2, '0') + '.png'), fullPage: true }) }
  }
  const post = async (where, body, cookie) => {
    const r = await fetch(plain + '/api' + where, { method: 'POST', headers: { 'content-type': 'application/json', 'x-halos': '1', ...(cookie && { cookie }) }, body: JSON.stringify(body) })
    return { status: r.status, body: await r.json(), cookie: r.headers.get('set-cookie')?.split(';')[0] }
  }
  const login = (name, password, more) => post('/login', { name, password, ...more })
  const button = (name, exact = true) => page.getByRole('button', { name, exact })
  const inDialog = (name) => page.locator('dialog[open]:not(.settings)').getByRole('button', { name, exact: true })
  const signOut = async () => { const close = page.locator('dialog.settings').getByRole('button', { name: 'Close' })
    if (await close.count()) await close.click()
    await button('Account').click(); await button('Sign out').click(); await page.getByRole('heading', { name: 'Sign in' }).waitFor() }
  const typed = async (name, password) => { await page.getByLabel('Name', { exact: true }).fill(name); await page.getByLabel('Password', { exact: true }).fill(password); await button('Sign in').click() }
  const ready = () => button('Account').waitFor()
  const open = async (hash) => { await page.goto(safe + '/#' + hash); await page.getByRole('heading', { name: 'How you sign in' }).waitFor() }
  const addPasskey = async (name, password) => {
    await button('Add a passkey').click()
    await page.getByLabel('Name for the passkey').fill(name)
    await page.getByLabel('Your password').fill(password)
    await inDialog('Continue').click()
    await page.getByText(name, { exact: true }).waitFor()
  }

  try {
    https(SITE)
    await start()
    browser = await chromium.launch({ args: [`--host-resolver-rules=MAP ${SITE} 127.0.0.1`, '--ignore-certificate-errors', '--no-proxy-server'] })
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, ignoreHTTPSErrors: true })
    page = await context.newPage()
    page.setDefaultTimeout(10000)
    page.on('pageerror', (e) => problems.push(e.message))
    page.on('console', (m) => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) problems.push(m.text()) })
    const cdp = await context.newCDPSession(page)
    await cdp.send('WebAuthn.enable')
    const device = { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true }
    const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', { options: device })

    let old, sam
    await step('Without HTTPS there is no button for a passkey, only the way to it', async () => {
      check((await post('/setup', { password: PASSWORD })).status === 200, 'setup')
      old = (await login('halos_admin', PASSWORD)).cookie
      await post('/users', { name: 'sam', password: 'sams long password', role: 'user' }, old)
      await page.goto(plain + '/#/system/signin')
      await typed('halos_admin', PASSWORD)
      await page.getByText('To add one, open halOS at').waitFor()
      check(await button('Add a passkey').count() === 0, 'the button should be missing')
    })
    await step('Add a passkey: a wrong password is refused, and other sign-ins end', async () => {
      await page.goto(safe + '/#/system/signin')
      await typed('halos_admin', PASSWORD)
      await open('/system/signin')
      await button('Add a passkey').click()
      await page.getByLabel('Name for the passkey').fill('My laptop')
      await page.getByLabel('Your password').fill('something else')
      await inDialog('Continue').click()
      await page.getByText('That isn’t the password', { exact: false }).or(page.getByText("That isn't the password", { exact: false })).waitFor()
      await inDialog('Cancel').click()
      await addPasskey('My laptop', PASSWORD)
      check((await fetch(plain + '/api/users', { headers: { cookie: old } })).status === 401, 'the other sign-in should have ended')
      check((fs.statSync(mainFile).mode & 0o777) === 0o600, 'only root may read the file')
    })
    await step('The password alone no longer opens the web page, and looks like a wrong one', async () => {
      const right = await login('halos_admin', PASSWORD), wrong = await login('halos_admin', 'nope nope nope')
      check(right.status === 401 && right.body.error === wrong.body.error, JSON.stringify([right, wrong]))
      check((await login('sam', 'sams long password')).status === 200, 'sam has none, so the password works')
    })
    await step('Sign in with the passkey, twice', async () => {
      for (let i = 0; i < 2; i++) { await signOut(); await button('Sign in with a passkey').click(); await ready() }
      await open('/system/signin')
      await page.getByText('Last used', { exact: false }).waitFor()
    })
    await step('An answer can’t be used again, and a passkey for another account or a changed one is refused', async () => {
      await signOut()
      let sent
      await page.route('**/api/login/passkey/finish', async (r) => { sent = r.request().postDataJSON(); await r.continue() })
      await button('Sign in with a passkey').click()
      await ready()
      await page.unroute('**/api/login/passkey/finish')
      check((await post('/login/passkey/finish', sent)).status === 409, 'the same answer again')
      const fresh = await post('/login/passkey', {})
      check((await post('/login/passkey/finish', { ...sent, id: fresh.body.id })).status === 401, 'an answer to another question')
      const again = await post('/login/passkey', {})
      const c = structuredClone(sent.credential)
      c.response.userHandle = Buffer.from(crypto.randomBytes(16)).toString('base64url')
      check((await post('/login/passkey/finish', { id: again.body.id, credential: c })).status === 401, 'another account')
    })
    await step('A user adds one too, and an admin takes it off', async () => {
      await signOut()
      await typed('sam', 'sams long password')
      await ready()
      await open('/access')
      await addPasskey('Sam’s phone', 'sams long password')
      check((await login('sam', 'sams long password')).status === 401, 'the password should be off')
      sam = (await context.cookies()).filter((c) => c.name.includes('halos_session')).map((c) => c.name + '=' + c.value).join('; ')
      check((await fetch(plain + '/api/users/halos_admin/factors', { method: 'DELETE', headers: { cookie: sam, 'x-halos': '1' } })).status === 403, 'only admins may')
      await signOut()
      // The key holds both now. This one is for the admin.
      const { credentials } = await cdp.send('WebAuthn.getCredentials', { authenticatorId })
      const main = JSON.parse(fs.readFileSync(mainFile)).id.replace(/-/g, '')
      for (const c of credentials) if (Buffer.from(c.userHandle, 'base64').toString('hex') !== main) await cdp.send('WebAuthn.removeCredential', { authenticatorId, credentialId: c.credentialId })
      await button('Sign in with a passkey').click()
      await ready()
      await page.goto(safe + '/#/credentials/users')
      await page.getByRole('row', { name: /sam/ }).getByText('Passkey').waitFor()
      await button('Reset the sign-in of sam').click()
      await inDialog('Remove').click()
      await page.getByRole('row', { name: /sam/ }).getByText('Password').waitFor()
      check((await login('sam', 'sams long password')).status === 200, 'the password should work again')
      check((await fetch(plain + '/api/usage/me', { headers: { cookie: sam } })).status === 401, 'sam should be signed out')
    })
    await step('Turning off HTTPS says what happens to passkeys, and the password works again', async () => {
      await page.goto(safe + '/#/settings/https')
      await page.locator('section').filter({ has: page.getByRole('heading', { name: 'HTTPS', exact: true }) }).getByRole('button', { name: 'Turn off' }).click()
      await page.locator('dialog[open]:not(.settings)').getByText('back to the password', { exact: false }).waitFor()
      await inDialog('Cancel').click()
      await stop()
      https('other.example.org')
      await start()
      check((await login('halos_admin', PASSWORD)).status === 200, 'a passkey for another name should not count')
      await stop()
      https(SITE)
      await start()
      check((await login('halos_admin', PASSWORD)).status === 401, 'with the name back, the passkey counts again')
    })
    await step('Removed at the display: that sign-in ends and the password works', async () => {
      await page.goto(safe + '/#/dashboard')
      await ready()
      fs.unlinkSync(mainFile) // what the menu does
      await page.getByRole('heading', { name: 'Sign in' }).waitFor()
      await typed('halos_admin', PASSWORD)
      await ready()
    })
    let secret, recovery
    await step('Set up an authenticator app', async () => {
      await open('/system/signin')
      await page.locator('section').filter({ has: page.getByRole('heading', { name: 'How you sign in' }) }).getByRole('button', { name: 'Set up' }).click()
      await page.getByLabel('Your password').fill(PASSWORD)
      await inDialog('Continue').click()
      const picture = page.getByAltText('QR code for the authenticator app')
      await picture.waitFor()
      check(await picture.evaluate((i) => i.naturalWidth > 100), 'the QR code should be drawn')
      if (process.env.E2E_SHOTS) await page.screenshot({ path: path.join(process.env.E2E_SHOTS, 'qr.png') })
      secret = (await page.locator('dialog[open]:not(.settings)').locator('code').innerText()).trim()
      await page.getByLabel('Code from the app').fill('000000')
      await inDialog('Turn on').click()
      await page.getByText('That code isn’t right', { exact: false }).waitFor()
      await page.getByLabel('Code from the app').fill(codeFor(secret))
      await inDialog('Turn on').click()
      await page.getByRole('heading', { name: 'Save your recovery codes' }).waitFor()
      recovery = (await page.locator('dialog[open]:not(.settings)').locator('code').innerText()).trim().split('\n')
      check(recovery.length === 8, 'eight codes')
      await inDialog('I saved them').click()
    })
    await step('Sign in with a code. Each works once', async () => {
      await signOut()
      await typed('halos_admin', PASSWORD)
      const next = codeFor(secret, 1)
      await page.getByLabel('Code', { exact: true }).fill(next)
      await button('Sign in').click()
      await ready()
      check((await login('halos_admin', PASSWORD, { code: next })).status === 401, 'the same code again')
      check((await login('halos_admin', PASSWORD, { code: recovery[0] })).body.state === 'ready', 'a recovery code')
      check((await login('halos_admin', PASSWORD, { code: recovery[0] })).status === 401, 'that one again')
      check((await login('halos_admin', 'wrong wrong', { code: recovery[1] })).status === 401, 'a code without the password')
      const r = await login('halos_admin', PASSWORD)
      check(r.body.code_needed && !r.cookie, 'without a code nobody gets in: ' + JSON.stringify(r))
    })
    await step('Many wrong codes stop it for a while', async () => {
      let last
      for (let i = 0; i < 6; i++) last = await login('halos_admin', PASSWORD, { code: 'zzzzzz' })
      check(last.status === 429, 'the sixth should be held back: ' + last.status)
      check((await login('halos_admin', PASSWORD, { code: recovery[2] })).status === 429, 'a right one too')
      await open('/system/signin')
      await button('Turn off').last().click()
      await page.getByLabel('Your password').fill(PASSWORD)
      await inDialog('Turn off').click()
      await page.getByText('8 recovery codes', { exact: false }).waitFor({ state: 'detached' })
      check((await login('halos_admin', PASSWORD)).body.state === 'ready', 'turned off, the password is enough')
      check(!fs.existsSync(mainFile), 'nothing should be left')
    })
    let link
    await step('An admin makes an invite link', async () => {
      await page.goto(safe + '/#/credentials/users')
      await button('Invite someone').click()
      await page.getByLabel('Who is it for?', { exact: false }).fill('Kim')
      await page.locator('dialog[open] select').first().selectOption('Standard')
      await button('Make link').click()
      link = (await page.locator('dialog[open] code').innerText()).trim()
      check(link.startsWith(safe + '/#/invite/'), 'the link: ' + link)
      await button('Done').click()
      await page.getByRole('row', { name: /Kim/ }).waitFor()
    })
    await step('Whoever opens it makes a user with that limit, once', async () => {
      const other = await browser.newContext({ viewport: { width: 390, height: 844 }, ignoreHTTPSErrors: true })
      const guest = await other.newPage()
      guest.setDefaultTimeout(10000)
      guest.on('pageerror', (e) => problems.push(e.message))
      const create = async (name) => {
        await guest.getByLabel('Name', { exact: true }).fill(name)
        await guest.getByLabel('Password', { exact: true }).fill('kims long password')
        await guest.getByLabel('Password again').fill('kims long password')
        await guest.getByRole('button', { name: 'Create my account' }).click()
      }
      await guest.goto(link)
      await create('sam')
      await guest.getByText('The name sam is taken.').waitFor()
      await create('kim')
      await guest.getByRole('button', { name: 'Menu' }).waitFor()
      const admin = (await login('halos_admin', PASSWORD)).cookie
      const kim = (await (await fetch(plain + '/api/users', { headers: { cookie: admin } })).json()).find((u) => u.name === 'kim')
      check(kim?.role === 'user' && kim.limit?.preset === 'Standard', JSON.stringify(kim))
      await guest.context().clearCookies()
      await guest.goto(link)
      await guest.reload()
      await guest.getByText('This invite link doesn’t work anymore', { exact: false }).waitFor()
      await other.close()
      await page.reload()
      await page.getByRole('row', { name: /kim/ }).waitFor()
      check(await page.getByRole('heading', { name: 'Invite links that wait' }).count() === 0, 'the used link should be gone')
    })
    check(!problems.length, 'The page had errors:\n' + problems.join('\n'))
    console.log('Every step passed.')
    code = 0
  } catch (e) {
    console.error('FAILED: ' + e.message + '\n' + lines.join('').slice(-1500))
    // What the page showed, for a failure that can't be seen: the checks keep the pictures in this folder.
    if (page) {
      const text = await page.evaluate(() => document.body.innerText).catch((x) => 'unreadable: ' + x.message)
      console.error('The page was at ' + page.url() + ' and showed:\n' + text.slice(0, 2000) + (problems.length ? '\nIts errors:\n' + problems.join('\n') : ''))
      fs.mkdirSync('/tmp/halos-e2e', { recursive: true })
      await page.screenshot({ path: '/tmp/halos-e2e/signin-failed.png', fullPage: true }).catch(() => {})
    }
  }
  await browser?.close()
  p?.removeAllListeners('exit')
  await stop()
  fs.rmSync(dir, { recursive: true, force: true })
  process.exit(code)
}
main()
