// Makes keys and approves a version in a real browser, as a person does, and checks the result with
// the tools that a release and a machine use. Usage: node signing/test.cjs
const { chromium } = require('playwright')
const { execFileSync } = require('child_process')
const fs = require('fs'), os = require('os'), path = require('path')

const tool = path.join(__dirname, 'approval.py')
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'halos-signing-'))
const run = (keys, ...args) => execFileSync(tool, args, { env: { ...process.env, KEYS: path.join(dir, keys) }, encoding: 'utf8', stdio: 'pipe' })
const withSecret = (key, ...args) => execFileSync(tool, args, { env: { ...process.env, HALOS_SIGNING_KEY: key }, encoding: 'utf8', stdio: 'pipe' }).trim()
const fails = (keys, why, ...args) => {
  try { run(keys, ...args) } catch (e) { return check(why.test(e.stderr), `refused: ${e.stderr.trim().split('\n')[0]}`) }
  check(false, `accepted, but should say ${why}`)
}
function check(ok, what) { console.log(`${ok ? 'ok   ' : 'FAIL '} ${what}`); if (!ok) process.exitCode = 1 }

(async () => {
  const browser = await chromium.launch()
  const page = await browser.newPage()
  page.on('pageerror', e => check(false, e.message))
  page.on('dialog', d => d.accept())
  const makeKeys = async folder => {
    await page.goto(`file://${__dirname}/approve.html`)
    await page.click('#tab-keys')
    await page.click('#make')
    await page.waitForSelector('#made:not([hidden])')
    const main = await page.textContent('#main-key'), spare = await page.textContent('#spare-key')
    await page.fill('#main-again', main.replace(/^./, c => c === 'A' ? 'B' : 'A'))
    await page.fill('#spare-again', spare.slice(-9))
    await page.click('#saved')
    check(await page.isHidden('#public') && /main key/.test(await page.textContent('#saved-note')), 'a wrong main key is noticed')
    await page.fill('#main-again', main)
    await page.fill('#spare-again', 'AAAA-AAAA')
    await page.click('#saved')
    check(await page.isHidden('#public'), 'a wrong spare key is noticed')
    await page.fill('#spare-again', spare.slice(-9).toLowerCase())
    await page.click('#saved')
    await page.waitForFunction(() => document.getElementById('public-keys').value)
    const open = await page.inputValue('#public-keys')
    check(!open.includes(main), 'the public text has no secret in it')
    run(folder, 'keys', open)
    return { main, spare }
  }
  const approve = async (request, key) => {
    await page.goto(`file://${__dirname}/approve.html`)
    await page.fill('#request', request)
    await page.fill('#secret', key)
    await page.click('#sign')
    await page.waitForFunction(() => document.getElementById('approval').value || document.getElementById('secret-note').textContent)
    return await page.inputValue('#approval') || Promise.reject(Error(await page.textContent('#secret-note')))
  }
  const digest = `sha256:${'12'.repeat(32)}`
  const mine = await makeKeys('mine'), other = await makeKeys('other')
  const request = run('mine', 'request', 'image', '0.0.7.1', digest)

  const approval = await approve(`Here it is:\n${request}\n`, mine.main)
  check(await page.inputValue('#secret') === '', 'the page forgets the key after signing')
  check((await page.textContent('#what')).includes('halOS 0.0.7.1'), 'the page names the version')
  check(/main key/.test(run('mine', 'image', '0.0.7.1', digest, approval, path.join(dir, 'a'))), 'an approval with the main key counts')
  check(/spare key/.test(run('mine', 'image', '0.0.7.1', digest, await approve(request, mine.spare), path.join(dir, 'b'))), 'one with the spare key too')
  check(/main key/.test(run('mine', 'image', '0.0.7.1', digest, withSecret(mine.main, 'sign', request), path.join(dir, 'g'))), 'the workflow signs with the same key as the page')
  try { withSecret(mine.main.replace(/.$/, c => c === '7' ? '8' : '7'), 'sign', request); check(false, 'the workflow took a mistyped key') } catch (e) { check(/mistake/.test(e.stderr) && !e.stderr.includes(mine.main.slice(0, 9)), 'the workflow notices a mistyped key, and doesn\'t print it') }
  // Many keys, since a mistake with leading zeros shows only now and then.
  for (let i = 0; i < 40; i++) run('mine', 'image', '0.0.7.1', digest, await approve(request, mine.main), path.join(dir, `many${i}`))
  check(true, '40 more approvals count')
  fails('other', /key that halOS doesn't know/, 'image', '0.0.7.1', digest, approval, path.join(dir, 'c'))
  fails('mine', /something else/, 'image', '0.0.7.2', digest, approval, path.join(dir, 'c'))
  fails('mine', /something else/, 'image', '0.0.7.1', `sha256:${'13'.repeat(32)}`, approval, path.join(dir, 'c'))
  check(/main key/.test(run('mine', 'verify', '0.0.7.1', digest, path.join(dir, 'a'))), 'a published signature is recognised')
  fails('mine', /No key of halOS/, 'verify', '0.0.7.2', digest, path.join(dir, 'a'))
  fails('mine', /No key of halOS/, 'verify', '0.0.7.1', `sha256:${'13'.repeat(32)}`, path.join(dir, 'a'))
  fails('other', /No key of halOS/, 'verify', '0.0.7.1', digest, path.join(dir, 'a'))
  await approve(request, other.main.replace(/.$/, c => c === '7' ? '8' : '7')).then(() => check(false, 'a typing mistake went unnoticed'), e => check(/mistake/.test(e.message), 'a typing mistake in the key is noticed'))

  const file = path.join(dir, 'engine.json')
  fs.writeFileSync(file, '{"id": "some-engine", "version": "1.2.3"}')
  run('mine', 'engine', file, await approve(run('mine', 'request', 'engine', file), mine.main))
  check(fs.existsSync(`${file}.sig`) && run('mine', 'engine-missing', file) === '', 'an engine file can be approved')
  fs.appendFileSync(file, '\n')
  check(run('mine', 'engine-missing', file).trim() === file, 'a changed engine file needs a new approval')

  // A release asks whether every engine file it takes along has its approval.
  const all = path.join(dir, 'engines')
  fs.mkdirSync(all)
  const one = path.join(all, 'one.json'), two = path.join(all, 'two.json')
  const sure = () => {
    try { execFileSync(path.join(__dirname, 'engines-approved.sh'), [all], { env: { ...process.env, KEYS: path.join(dir, 'mine') }, encoding: 'utf8', stdio: 'pipe' }); return '' } catch (e) { return e.stdout || 'failed' }
  }
  check(/no engine files/.test(sure()), 'a release without engine files is stopped')
  for (const [f, id] of [[one, 'one'], [two, 'two']]) {
    fs.writeFileSync(f, `{"id": "${id}", "version": "1"}\n`)
    run('mine', 'engine', f, withSecret(mine.main, 'sign', run('mine', 'request', 'engine', f).trim()))
  }
  check(sure() === '', 'approved engine files may be released')
  const kept = fs.readFileSync(`${two}.sig`)
  fs.rmSync(`${two}.sig`)
  check(sure().includes(two) && !sure().includes(one), 'an engine file without an approval stops a release')
  fs.copyFileSync(`${one}.sig`, `${two}.sig`)
  check(sure().includes(two), 'so does the approval of another file')
  fs.writeFileSync(`${two}.sig`, 'not an approval')
  check(/can't be read/.test(sure()), 'and one that can\'t be read')
  fs.writeFileSync(`${two}.sig`, kept)
  fs.appendFileSync(two, ' ')
  check(sure().includes(two), 'and a file changed after its approval')
  fs.writeFileSync(two, '{"id": "two", "version": "1"}\n')
  check(sure() === '', 'the file as it was approved is fine again')
  const others = () => { try { execFileSync(path.join(__dirname, 'engines-approved.sh'), [all], { env: { ...process.env, KEYS: path.join(dir, 'other') }, stdio: 'pipe' }); return true } catch { return false } }
  check(!others(), 'and an approval by a key that isn\'t halOS\'s')

  // The approval page shows what changed since the last approval that fits, also if that file changed since.
  const repo = path.join(dir, 'repo')
  for (const [from, to] of [['../scripts/engine-diff.sh', 'scripts/engine-diff.sh'], ['approval.py', 'signing/approval.py']]) {
    fs.mkdirSync(path.join(repo, path.dirname(to)), { recursive: true })
    fs.copyFileSync(path.join(__dirname, from), path.join(repo, to))
    fs.chmodSync(path.join(repo, to), 0o755)
  }
  fs.mkdirSync(path.join(repo, 'engines'))
  const engine = path.join(repo, 'engines/some.json')
  const git = (...args) => execFileSync('git', ['-C', repo, '-c', 'user.name=test', '-c', 'user.email=test@localhost', '-c', 'commit.gpgsign=false', ...args], { stdio: 'pipe' })
  const diff = () => execFileSync(path.join(repo, 'scripts/engine-diff.sh'), ['engines/some.json'], { env: { ...process.env, KEYS: path.join(dir, 'mine') }, encoding: 'utf8', stdio: 'pipe' })
  fs.writeFileSync(engine, '{"id": "some", "version": "1"}\n')
  git('init', '-q'); git('add', '.'); git('commit', '-qm', 'new')
  check(diff().includes('no approved version') && diff().includes('"version": "1"'), 'a file never approved is shown whole')
  run('mine', 'engine', engine, withSecret(mine.main, 'sign', run('mine', 'request', 'engine', engine).trim()))
  git('add', '.'); git('commit', '-qm', 'approved')
  fs.writeFileSync(engine, '{"id": "some", "version": "2"}\n')
  fs.appendFileSync(`${engine}.sig`, '\n')
  git('commit', '-qam', 'changed')
  check(diff().includes('-{"id": "some", "version": "1"}') && diff().includes('+{"id": "some", "version": "2"}'), 'a touched approval hides no change')
  fs.writeFileSync(`${engine}.sig`, 'not an approval')
  git('commit', '-qam', 'broken')
  check(diff().includes('+{"id": "some", "version": "2"}'), 'a broken approval counts as none')

  for (const bad of ['hello', '[]', '[{"halos":"0.0.7","image":"xyz"}]', '[{"anything":"else"}]', request.slice(0, 40)]) {
    await page.goto(`file://${__dirname}/approve.html`)
    await page.fill('#request', bad); await page.fill('#secret', mine.main)
    check(await page.isDisabled('#sign'), `it won't approve ${bad.trim().slice(0, 30)}`)
  }
  await browser.close()
  fs.rmSync(dir, { recursive: true })
})()
