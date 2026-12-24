// Light Markdown for chat replies: headings, paragraphs, lists, code, bold, italic and links.
// It builds elements, never HTML text, so a reply cannot add markup of its own.
import type { ComponentChildren, JSX } from 'preact'
import { pieces, type Piece } from './inline'
import { Copy } from './ui'

const show = (p: Piece): ComponentChildren =>
  typeof p === 'string' ? p
    : p.kind === 'code' ? <code>{p.text}</code>
      // Only the help makes links that start with #. They stay in this tab.
      : p.kind === 'link' ? (p.to.startsWith('#') ? <a href={p.to}>{p.text}</a> : <a href={p.to} target="_blank" rel="noreferrer noopener">{p.text}</a>)
        : p.kind === 'bold' ? <b>{p.inside.map(show)}</b>
          : <em>{p.inside.map(show)}</em>
const inline = (text: string, help: boolean): ComponentChildren[] => pieces(text, help).map(show)
// A file wraps its paragraphs, so the help joins their lines.
const lines = (l: string[], help: boolean) => help ? inline(l.join(' '), help) : l.flatMap((x, i) => (i ? [<br />, ...inline(x, help)] : inline(x, help)))

const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/
const FENCE = /^\s*(```+|~~~+)\s*([\w+#.-]*)/

function list(src: string[], help: boolean): JSX.Element {
  const [, indent, mark] = src[0].match(ITEM)!
  const items: { text: string[]; sub: string[] }[] = []
  for (const l of src) {
    const m = l.match(ITEM)
    const item = items.at(-1)
    if (m && (m[1].length <= indent.length || !item)) items.push({ text: [m[3]], sub: [] })
    else if (item && (m || item.sub.length)) item.sub.push(l)
    else item?.text.push(l.trim())
  }
  const li = items.map((i) => <li>{lines(i.text, help)}{i.sub.length > 0 && list(i.sub, help)}</li>)
  return /\d/.test(mark) ? <ol start={parseInt(mark)}>{li}</ol> : <ul>{li}</ul>
}

export function Markdown({ text, help = false }: { text: string; help?: boolean }) {
  const src = text.replace(/\r/g, '').split('\n')
  const out: ComponentChildren[] = []
  let i = 0
  while (i < src.length) {
    const l = src[i]
    const fence = l.match(FENCE)
    if (fence) {
      const code: string[] = []
      i++
      while (i < src.length && !src[i].trim().startsWith(fence[1])) code.push(src[i++])
      i++
      const body = code.join('\n')
      out.push(<div class="codeblock"><div class="r nw sm"><span class="fill">{fence[2]}</span><Copy text={body} /></div><pre tabIndex={0}><code>{body}</code></pre></div>)
    } else if (!l.trim()) i++
    else if (/^#{1,6}\s/.test(l)) { out.push(<h3>{inline(l.replace(/^#+\s*/, '').replace(/\s#+$/, ''), help)}</h3>); i++ }
    else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(l)) i++
    else if (ITEM.test(l)) {
      const part: string[] = []
      while (i < src.length && !FENCE.test(src[i])) {
        // A blank line ends the list, unless another item follows it.
        if (!src[i].trim()) { if (ITEM.test(src[i + 1] ?? '')) { i++; continue } break }
        part.push(src[i++])
      }
      out.push(list(part, help))
    } else {
      const part: string[] = []
      while (i < src.length && src[i].trim() && !FENCE.test(src[i]) && !ITEM.test(src[i]) && !/^#{1,6}\s/.test(src[i])) part.push(src[i++])
      out.push(<p>{lines(part, help)}</p>)
    }
  }
  return <div class="md">{out}</div>
}
