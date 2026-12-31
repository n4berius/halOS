#!/usr/bin/env node
// The tour of halos_admin and the built-in help, in a real browser on the stand-ins of dev/run.sh.
//
//   node dev/tour_test.cjs
//   E2E_SHOTS=DIR   also keep pictures
'use strict'
const { chromium } = require('playwright')
const fs = require('fs')
const os = require('os')
const path = require('path')
const { startAll } = require('./e2e.cjs')

const PASSWORD = 'correct horse battery'
const SHOTS = process.env.E2E_SHOTS
const check = (ok, message) => { if (!ok) throw new Error(message) }

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-tour-'))
  let own = await startAll({ HALOS_DEV_DIR: dir })
  let browser, page, code = 1
  const problems = []
  const card = () => page.getByRole('region', { name: /./ }).filter({ has: page.getByText(/^Tour, step/) })
  const button = (name) => page.getByRole('button', { name, exact: true })
  const heading = (name) => page.getByRole('heading', { name, exact: true })
  const shot = async (name) => { if (SHOTS) { fs.mkdirSync(SHOTS, { recursive: true }); await page.screenshot({ path: path.join(SHOTS, name + '.png') }) } }
  const noCard = async () => { await page.getByRole('heading', { level: 1 }).waitFor(); await page.waitForTimeout(500); check(await card().count() === 0, 'The tour is still there') }
  // A step shows its title, and outlines one thing on its page.
  const at = async (number, title) => {
    await card().getByText(`Tour, step ${number} of`).waitFor()
    // Not by its role: a page can have a heading with the same words.
    await page.locator('#tour-title').getByText(title, { exact: true }).waitFor()
    // By its name: the outline of the step before can still be there for a moment.
    await page.locator(`[data-toured][data-tour="${TARGETS[title]}"]`).waitFor()
    check(await page.locator('[data-toured]').count() === 1, title + ': one thing is outlined')
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
    check(wide <= 0, `${title}: the page is ${wide} px wider than the window`)
  }
  const signIn = async (name = 'halos_admin', password = PASSWORD) => {
    await page.getByLabel('Name', { exact: true }).fill(name)
    await page.getByLabel(/^Password/).fill(password)
    await button('Sign in').click()
  }
  const signOut = async () => { await button('Account').click(); await button('Sign out').click(); await heading('Sign in').waitFor() }
  const TARGETS = { 'Welcome to halOS': 'status', 'Pick a model': 'models', 'Start it': 'status', 'Ask it something': 'chat', 'Save your recovery key': 'recovery', Updates: 'updates', 'People and limits': 'users', HTTPS: 'https', 'Back up your settings': 'backup', 'That’s the tour': 'tour-again' }
  const STEPS = ['Welcome to halOS', 'Pick a model', 'Start it', 'Ask it something', 'Save your recovery key', 'Updates', 'People and limits', 'HTTPS', 'Back up your settings', 'That’s the tour']

  try {
    browser = await chromium.launch()
    const open = async (size) => {
      page = await browser.newPage({ viewport: size })
      page.setDefaultTimeout(15000)
      page.on('pageerror', (e) => problems.push(e.message))
      await page.goto(own.base)
    }
    await open({ width: 1280, height: 900 })

    console.log('The tour starts after the first setup, and its title has the focus')
    await page.getByLabel(/^Password(?! again)/).fill(PASSWORD)
    await page.getByLabel('Password again').fill(PASSWORD)
    await button('Save and continue').click()
    await at(1, STEPS[0])
    await page.waitForFunction(() => document.activeElement?.id === 'tour-title')
    await shot('1-welcome')

    console.log('From an empty machine to a first answer, with the tour open')
    await button('Next').click()
    await at(2, STEPS[1])
    await shot('2-model')
    const best = page.locator('.mitem').filter({ hasText: 'Best match' }).filter({ has: page.getByRole('button', { name: /^Download/ }) })
    await best.getByRole('button', { name: /^Download/ }).click()
    await card().getByRole('button', { name: 'Go to this step' }).waitFor() // the download went elsewhere
    await button('Next').click()
    await at(3, STEPS[2])
    await button('Use this model').click({ timeout: 90000 })
    await card().getByText(/^Done: .* is running\.$/).waitFor({ timeout: 90000 })
    await button('Next').click()
    await at(4, STEPS[3])
    await page.getByLabel('Your message').fill('Hello there')
    await button('Send').click()
    await page.locator('.msg.bot').last().getByText(/tokens per second/).waitFor({ timeout: 60000 })
    await shot('4-chat')

    console.log('The rest of the steps, a reload, and back')
    for (let n = 5; n <= STEPS.length; n++) {
      await button('Next').click()
      await at(n, STEPS[n - 1])
      await shot(n + '-step')
    }
    await page.reload()
    await at(STEPS.length, STEPS.at(-1))
    await button('Back').click()
    await at(STEPS.length - 1, STEPS.at(-2))
    await button('Next').click()
    await button('Finish').click()
    await noCard()
    await page.reload()
    await noCard()

    console.log('Taking it again, with the keyboard, and skipping it')
    await page.goto(own.base + '/#/help')
    await button('Take the tour').focus()
    await page.keyboard.press('Enter')
    await at(1, STEPS[0])
    // The step takes the focus a moment after it shows, and would take it from the button.
    await page.waitForFunction(() => document.activeElement?.id === 'tour-title')
    await button('Next').focus()
    await page.keyboard.press('Enter')
    await at(2, STEPS[1])
    await button('Skip the tour').click()
    await noCard()
    await button('Account').click()
    await button('Take the tour').click()
    await at(1, STEPS[0])
    await button('Skip the tour').click()

    console.log('The help: from a page, its links, and its search')
    await page.goto(own.base + '/#/models')
    await page.getByRole('link', { name: 'Help about Models' }).click()
    await heading('Models').last().waitFor()
    await shot('help-article')
    for (const id of ['first-steps', 'models', 'chat', 'sounds', 'speech', 'artifacts', 'engine', 'apps', 'people', 'sign-in', 'network', 'updates', 'backups', 'monitoring', 'problems']) {
      await page.goto(own.base + '/#/help/' + id)
      await page.locator('article h2').waitFor()
      const text = await page.locator('article').innerText()
      check(!/\]\(|\.md\)/.test(text), id + ': a link shows as text')
      for (const to of await page.locator('article .md a[href^="#/help/"]').evaluateAll((all) => all.map((a) => a.hash))) {
        check(fs.existsSync(path.join(__dirname, '../docs/help', to.slice('#/help/'.length) + '.md')), id + ' links to ' + to)
      }
    }
    await page.goto(own.base + '/#/help')
    await page.getByLabel('Search the help').fill('TPM')
    check((await page.locator('.toc a').allInnerTexts()).join() === 'Backups and the recovery key', 'The search finds by what an article says')
    await shot('help')

    console.log('A user gets the help for users, and no tour')
    await page.goto(own.base + '/#/credentials/users')
    await button('Add a user').click()
    await page.getByRole('dialog').getByLabel('Name', { exact: true }).fill('sam')
    await page.getByRole('dialog').getByLabel(/^Password/).fill(PASSWORD)
    await page.getByRole('dialog').getByRole('button', { name: 'Add user' }).click()
    await page.getByRole('dialog').waitFor({ state: 'detached' })
    await signOut()
    await signIn('sam')
    await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Help', exact: true }).click()
    await page.locator('.toc a').first().waitFor()
    await noCard()
    check(await button('Take the tour').count() === 0, 'The tour is for halos_admin only')
    check(await page.locator('.toc a').count() === 11, 'A user sees eleven articles')

    console.log('A halOS from before the tour only offers it, once')
    await page.close()
    await own.stop()
    const file = path.join(dir, 'state/web.json')
    const web = JSON.parse(fs.readFileSync(file, 'utf8'))
    delete web.tour
    fs.writeFileSync(file, JSON.stringify(web))
    own = await startAll({ HALOS_DEV_DIR: dir })
    await open({ width: 390, height: 844 })
    await signIn()
    await heading('New: a tour of halOS').waitFor()
    await noCard()
    await shot('offer-phone')
    await button('No thanks').click()
    await page.reload()
    await page.getByRole('heading', { level: 1 }).waitFor()
    await page.waitForTimeout(500)
    check(await heading('New: a tour of halOS').count() === 0, 'The offer comes back')

    console.log('On a phone every step fits')
    await button('Menu').click()
    await button('Account').click()
    await button('Take the tour').click()
    for (let n = 1; n <= STEPS.length; n++) {
      await at(n, STEPS[n - 1])
      await shot('phone-' + n)
      if (n < STEPS.length) await button('Next').click()
    }
    check(!problems.length, 'The browser reported:\n' + problems.join('\n'))
    console.log('Every step passed.')
    code = 0
  } catch (e) {
    console.error('FAILED: ' + e.message)
    if (page && !page.isClosed()) { await page.screenshot({ path: '/tmp/halos-tour-failed.png' }).catch(() => {}); console.error('Picture: /tmp/halos-tour-failed.png') }
    console.error(own.log())
  } finally {
    await browser?.close()
    await own.stop()
    fs.rmSync(dir, { recursive: true, force: true })
  }
  process.exit(code)
}
main()
