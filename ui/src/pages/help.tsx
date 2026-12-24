// The built-in help. It is part of the page, so it works without internet.
/// <reference types="vite/client" />
import { useEffect, useState } from 'preact/hooks'
import { ARTICLES } from '../guide'
import { Markdown } from '../markdown'
import { isAdmin } from '../store'
import { isMain, startTour } from '../tour'

const FILES = import.meta.glob<string>('../../../docs/help/*.md', { query: '?raw', import: 'default', eager: true })

const read = (id: string) => {
  const [title, ...body] = (FILES[`../../../docs/help/${id}.md`] ?? '# ' + id).split('\n')
  return { id, title: title.replace(/^#\s*/, ''), body: body.join('\n') }
}

export function Help({ sub }: { sub: string[] }) {
  const [find, setFind] = useState('')
  const all = ARTICLES.filter((a) => a.users || isAdmin()).map((a) => read(a.id))
  const one = all.find((a) => a.id === sub[0])
  useEffect(() => { scrollTo(0, 0) }, [sub[0]])
  if (one) return (
    <article class="pn c doc">
      <a href="#/help">All help</a>
      <h2>{one.title}</h2>
      <Markdown text={one.body} help />
    </article>
  )
  const q = find.trim().toLowerCase()
  const hits = all.filter((a) => !q || (a.title + a.body).toLowerCase().includes(q))
  return (
    <div class="doc c">
      {isMain() && <section class="pn r" data-tour="tour-again"><p class="grow">The tour walks through halOS, from a first model to backups.</p><button type="button" class="b" onClick={startTour}>Take the tour</button></section>}
      <input class="in" type="search" aria-label="Search the help" placeholder="Search the help" value={find} onInput={(e) => setFind(e.currentTarget.value)} />
      <section class="pn">
        {hits.length ? <ul class="rows toc">{hits.map((a) => <li key={a.id}><a href={'#/help/' + a.id}>{a.title}</a></li>)}</ul> : <p class="mut">Nothing found. Try another word.</p>}
      </section>
    </div>
  )
}
