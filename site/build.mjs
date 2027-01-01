// Builds the website in site/dist from the files the repository already has: README.md, INSTALL.md,
// docs/, netboot/README.md, CHANGELOG.md and SECURITY.md. Change the text there, not here.
// The front page takes its introduction, warning and features from README.md.
//
//   npm ci --ignore-scripts && npm run build     (in site/)
//
// HALOS_RELEASE=v0.1.3 names the latest release: "What's new" then leaves out newer versions.
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join, posix } from 'node:path'
import { fileURLToPath } from 'node:url'
import { Marked } from 'marked'
import { ARTICLES } from '../ui/src/guide.ts'

const HERE = dirname(fileURLToPath(import.meta.url))
const ROOT = dirname(HERE)
const OUT = join(HERE, 'dist')
const REPO = 'https://github.com/n4berius/halOS'
const RELEASE = process.env.HALOS_RELEASE?.replace(/^v/, '') || ''

const read = (file) => readFileSync(join(ROOT, file), 'utf8')

// The repository's files that are pages of the site.
const PAGES = {
  'README.md': 'index.html',
  'docs/apps.md': 'apps.html',
  'docs/nexus.md': 'nexus.html',
  'docs/ui.md': 'screenshots.html',
  'INSTALL.md': 'install.html',
  'docs/hardware.md': 'hardware.html',
  'netboot/README.md': 'network-start.html',
  'CHANGELOG.md': 'whats-new.html',
  'SECURITY.md': 'security.html',
}
for (const { id } of ARTICLES) PAGES[`docs/help/${id}.md`] = `help/${id}.html`

const slug = (text) => text.toLowerCase().replace(/<[^>]*>/g, '').replace(/&[a-z#0-9]+;/g, '').replace(/[^\p{L}\p{N} _-]/gu, '').replace(/ /g, '-')

// Where a link in the file `from` leads, seen from the page `page` of the site. A file that is a page
// leads there, a picture is copied along, and everything else is on GitHub.
function link(url, from, page) {
  if (/^([a-z]+:|#|\/\/)/i.test(url)) return url
  const [path, hash] = url.split('#')
  const file = posix.join(posix.dirname(from), path).replace(/\/$/, '')
  let to = PAGES[file]
  if (!to && file.startsWith('docs/images/')) to = file.slice('docs/'.length)
  if (!to) {
    if (!existsSync(join(ROOT, file))) throw new Error(`${from} links to ${url}, which isn't there.`)
    return `${REPO}/${/\.[a-z0-9]+$/i.test(file) ? 'blob' : 'tree'}/main/${file}`
  }
  return posix.relative(posix.dirname(page), to) + (hash ? '#' + hash : '')
}

function markdown(text, from, page) {
  const seen = new Map()
  const marked = new Marked({
    renderer: {
      // The same names for headings as GitHub gives them, so links with # work in both places.
      heading({ tokens, depth }) {
        const html = this.parser.parseInline(tokens)
        let id = slug(html)
        const n = seen.get(id) ?? 0
        seen.set(id, n + 1)
        if (n) id += '-' + n
        return `<h${depth} id="${id}">${html}</h${depth}>\n`
      },
    },
  })
  return marked.parse(text)
    .replace(/<table>/g, '<div class="scroll"><table>').replace(/<\/table>/g, '</table></div>')
    .replace(/<blockquote>\s*<p>\[!(WARNING|NOTE|IMPORTANT)\]\s*/g, '<blockquote class="note"><p>')
    .replace(/(href|src|srcset)="([^"]*)"/g, (_, attr, url) => `${attr}="${link(url.replace(/&amp;/g, '&'), from, page).replace(/&/g, '&amp;')}"`)
}

// The three products, each with its own front page. halOS has more pages under it.
const PRODUCTS = [
  ['index.html', 'halOS', 'The server'],
  ['apps.html', 'Apps', 'Computer and phone'],
  ['nexus.html', 'Nexus', 'All your machines'],
]
const NAV = [
  ['index.html#features', 'Features'],
  ['screenshots.html', 'Screenshots'],
  ['install.html', 'Install'],
  ['hardware.html', 'Hardware'],
  ['help/index.html', 'Help'],
  ['whats-new.html', "What's new"],
]

function write(page, title, body, { wide = false } = {}) {
  const to = (url) => posix.relative(posix.dirname(page), url.split('#')[0]) + (url.includes('#') ? '#' + url.split('#')[1] : '')
  const product = page === 'apps.html' || page === 'nexus.html' ? page : 'index.html'
  const tabs = PRODUCTS.map(([url, name, what]) => `<a href="${to(url)}"${url === product ? ' aria-current="true"' : ''}><b>${name}</b><span>${what}</span></a>`).join('')
  const nav = NAV.map(([url, name]) => {
    const here = url === page || (url.startsWith('help/') && page.startsWith('help/'))
    return `<a href="${to(url)}"${here ? ' aria-current="page"' : ''}>${name}</a>`
  }).join('')
  mkdirSync(dirname(join(OUT, page)), { recursive: true })
  writeFileSync(join(OUT, page), `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="description" content="halOS turns an AMD Strix Halo machine into an LLM server that you manage from a browser.">
<title>${title}</title>
<link rel="icon" href="${to('images/icon.svg')}" type="image/svg+xml">
<link rel="stylesheet" href="${to('site.css')}">
</head>
<body>
<header class="top"><div>
<a class="brand" href="${to('index.html')}"><img src="${to('images/logo-dark.svg')}" alt="" width="30" height="30">halOS</a>
<nav class="products" aria-label="Products">${tabs}</nav>
<a class="source" href="${product === 'apps.html' ? REPO + '-desktop' : product === 'nexus.html' ? REPO + '-nexus' : REPO}">GitHub</a>
</div></header>
${product === 'index.html' ? `<nav class="pages" aria-label="halOS pages"><div>${nav}</div></nav>` : ''}
<main${wide ? ' class="wide"' : ''}>
${body}
</main>
<footer><div>
<p>halOS is open source under the <a href="${REPO}/blob/main/LICENSE">MIT license</a>.</p>
<p><a href="${to('security.html')}">Security</a> · <a href="${REPO}/issues/new">Report an issue</a> · <a href="${REPO}/releases">Releases</a></p>
</div></footer>
</body>
</html>
`)
}

// The part of a file under a "## " heading, without the heading.
function section(text, heading, file) {
  const part = text.split(/^## /m).find((p) => p.startsWith(heading + '\n'))
  if (!part) throw new Error(`${file} has no heading "## ${heading}", which the front page needs.`)
  return part.slice(heading.length).trim()
}

function frontPage() {
  const readme = read('README.md')
  const page = 'index.html'
  const intro = readme.split('\n').find((l) => l.startsWith('halOS is '))
  const warning = readme.match(/(^>.*\n)+/m)?.[0]
  if (!intro || !warning) throw new Error('README.md lacks the introduction or the warning that the front page shows.')

  // Each bold line in the Features section starts a card; what follows the list is shown under the cards.
  const features = section(readme, 'Features', 'README.md')
  const cards = []
  const rest = []
  for (const block of features.split(/\n\n+/)) {
    const group = block.match(/^\*\*(.+)\*\*\n([\s\S]+)$/)
    if (group) cards.push(`<section class="card"><h3>${group[1]}</h3>${markdown(group[2], 'README.md', page)}</section>`)
    else rest.push(block)
  }

  const needs = section(read('INSTALL.md') .replace('You need:', '## You need'), 'You need', 'INSTALL.md').split(/\n\n/)[0]

  const shot = (name, alt, caption) => `<figure><a href="screenshots.html"><img src="images/ui/${name}.webp" alt="${alt}" loading="lazy" width="3360" height="2000"></a><figcaption>${caption}</figcaption></figure>`

  write(page, 'halOS: your own LLM server, run from a browser', `
<section class="hero">
<h1>Your own LLM server, run from a browser</h1>
${markdown(intro, 'README.md', page)}
<p class="actions"><a class="button primary" href="${REPO}/releases/latest">Download${RELEASE ? ' ' + RELEASE : ''} for a USB drive</a><a class="button" href="network-start.html">Start it from the network</a></p>
<p class="small">Free and open source. <a href="install.html">How to install it</a></p>
</section>
${markdown(warning, 'README.md', page)}
<picture class="big">
<source media="(prefers-color-scheme: dark)" srcset="images/ui/dashboard-dark.webp">
<img src="images/ui/dashboard-light.webp" alt="The halOS Overview page: the running model, its memory use, alerts, the address for apps, and a chat panel" width="3360" height="2000">
</picture>
<p class="small center">Sample data. <a href="screenshots.html">See the other pages</a>.</p>

<h2 id="fits">Does your machine fit?</h2>
<div class="two">
<div>
<p>You need:</p>
${markdown(needs, 'INSTALL.md', page)}
</div>
<div>
<p><strong>Tried on one machine so far:</strong> the AMD Ryzen AI Halo with 128 GB.</p>
<p>Other Strix Halo machines, such as the Framework Desktop or the GMKtec EVO-X2, are expected to work, but nobody has tried them. <a href="hardware.html">Look up yours</a>.</p>
</div>
</div>

<h2 id="try">Try it</h2>
<ol class="steps">
<li><h3>Start it without installing</h3><p>Start the machine from a <a href="install.html#from-a-usb-drive">USB drive</a> and choose <strong>Run halOS without installing it</strong>, or start it <a href="network-start.html">from the network</a> through netboot.xyz. The network start needs Secure Boot off. No disk is touched.</p></li>
<li><h3>Open it in a browser</h3><p>Go to the address that the machine's display shows. Pick a model, download it and chat.</p></li>
<li><h3>Install it when you like</h3><p>Choose <strong>Install halOS</strong> and a drive. <strong>The drive you choose is erased</strong>, unless halOS is on it already. <a href="install.html">All the steps</a></p></li>
</ol>

<h2 id="screens">What it looks like</h2>
<div class="shots">
${shot('models', 'The Models page, with memory bars for each model', 'Models that fit your machine')}
${shot('chat', 'The Chat page with an answer from a model', 'Chat in the browser')}
${shot('reporting', 'Charts of speed, memory and temperatures', 'Speed, memory and temperatures')}
${shot('system', 'The Settings window, showing the hardware', 'Hardware, updates and backups')}
</div>
<p class="center"><a class="button" href="screenshots.html">All screenshots</a></p>

<h2 id="family">Also part of halOS</h2>
<div class="shots family">
<figure><a href="apps.html"><img src="images/apps/chat.webp" alt="A chat in the app on a computer" loading="lazy" width="2400" height="1520"></a><figcaption><a href="apps.html">Apps for computer and phone</a><span>Chat, projects and Code Mode. No downloads yet.</span></figcaption></figure>
<figure><a href="nexus.html"><img src="images/nexus/overview.webp" alt="Three machines on the page of halOS Nexus" loading="lazy" width="2560" height="1440"></a><figcaption><a href="nexus.html">halOS Nexus</a><span>One page and one address for several machines. Just started.</span></figcaption></figure>
</div>

<h2 id="features">Features</h2>
<div class="cards">${cards.join('\n')}</div>
${markdown(rest.join('\n\n'), 'README.md', page)}
`, { wide: true })
}

// Versions newer than the latest release aren't out yet.
function changelog() {
  const text = read('CHANGELOG.md')
  if (!RELEASE) return text
  const newer = (v) => {
    const a = v.split('.').map(Number)
    const b = RELEASE.split('.').map(Number)
    for (let i = 0; i < 4; i++) if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) > (b[i] ?? 0)
    return false
  }
  return text.split(/^(?=## )/m).filter((part) => {
    const version = part.match(/^## (\d+(\.\d+)+)/)?.[1]
    return !version || !newer(version)
  }).join('')
}

function helpPages() {
  const articles = ARTICLES.map(({ id }) => ({ id, text: read(`docs/help/${id}.md`), title: read(`docs/help/${id}.md`).split('\n')[0].replace(/^#\s*/, '') }))
  const listed = new Set(articles.map((a) => a.id + '.md'))
  const missing = readdirSync(join(ROOT, 'docs/help')).filter((f) => f.endsWith('.md') && !listed.has(f))
  if (missing.length) throw new Error(`ui/src/guide.ts doesn't list ${missing.join(', ')}.`)
  const list = (current) => articles.map((a) => `<li><a href="${a.id}.html"${a.id === current ? ' aria-current="page"' : ''}>${a.title}</a></li>`).join('')
  for (const a of articles) {
    const page = `help/${a.id}.html`
    write(page, `${a.title} · halOS help`, `<div class="help"><article>${markdown(a.text, `docs/help/${a.id}.md`, page)}</article><nav aria-label="Help articles"><h2>Help</h2><ul>${list(a.id)}</ul></nav></div>`, { wide: true })
  }
  write('help/index.html', 'Help · halOS', `<h1>Help</h1>
<p>halOS has these texts built in, so they work without internet: each of its pages has a Help link.</p>
<ul class="toc">${list()}</ul>
<p>Before you install: <a href="../install.html">Installing halOS</a> and <a href="../network-start.html">halOS from the network</a>.</p>`)
}

// Every link and picture must lead somewhere, and every #name must exist.
function check() {
  const pages = readdirSync(OUT, { recursive: true }).filter((f) => f.endsWith('.html')).map((f) => f.replaceAll('\\', '/'))
  const html = new Map(pages.map((p) => [p, readFileSync(join(OUT, p), 'utf8')]))
  const broken = []
  for (const [page, text] of html) {
    for (const [, url] of text.matchAll(/(?:href|src|srcset)="([^"]*)"/g)) {
      if (/^([a-z]+:|\/\/)/i.test(url)) continue
      const [path, hash] = url.split('#')
      const file = path ? posix.join(posix.dirname(page), path) : page
      if (!existsSync(join(OUT, file)) || (hash && !html.get(file)?.includes(`id="${hash}"`))) broken.push(`${page}: ${url}`)
    }
  }
  if (broken.length) throw new Error('Broken links:\n' + broken.join('\n'))
  return pages.length
}

rmSync(OUT, { recursive: true, force: true })
mkdirSync(join(OUT, 'images/ui'), { recursive: true })
mkdirSync(join(OUT, 'fonts'))
for (const f of readdirSync(join(ROOT, 'docs/images'), { recursive: true })) if (/\.(svg|webp|png)$/.test(f)) mkdirSync(dirname(join(OUT, 'images', f)), { recursive: true }), copyFileSync(join(ROOT, 'docs/images', f), join(OUT, 'images', f))

// The same fonts as halOS's own pages, served from here: a visitor's browser asks no other site.
const fonts = []
for (const [pkg, family, weights] of [['hanken-grotesk', 'Hanken Grotesk', [400, 500, 600, 700]], ['jetbrains-mono', 'JetBrains Mono', [400]]]) {
  for (const weight of weights) {
    const file = `${pkg}-latin-${weight}-normal.woff2`
    copyFileSync(join(HERE, 'node_modules/@fontsource', pkg, 'files', file), join(OUT, 'fonts', file))
    fonts.push(`@font-face { font-family: '${family}'; font-weight: ${weight}; font-display: swap; src: url(fonts/${file}) format('woff2'); }`)
  }
}
writeFileSync(join(OUT, 'site.css'), fonts.join('\n') + '\n' + readFileSync(join(HERE, 'site.css'), 'utf8'))

frontPage()
for (const [file, page] of Object.entries(PAGES)) {
  if (page === 'index.html' || page.startsWith('help/')) continue
  const text = file === 'CHANGELOG.md' ? changelog() : read(file)
  const title = text.match(/^# (.+)$/m)?.[1] ?? 'halOS'
  // The tour of the pages ends its introduction with a way back to the README, which is the front page here.
  write(page, title.startsWith('halOS') ? title : `${title} · halOS`, markdown(text.replace('[Back to the README](../README.md)\n', ''), file, page), { wide: ['screenshots.html', 'hardware.html', 'apps.html', 'nexus.html'].includes(page) })
}
helpPages()
console.log(`${check()} pages in site/dist`)
