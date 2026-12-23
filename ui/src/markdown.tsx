// Light Markdown for chat replies: headings, paragraphs, lists, code, bold, italic and links.
// It builds elements, never HTML text, so a reply cannot add markup of its own.
import type { ComponentChildren, JSX } from 'preact'
import { Copy } from './ui'

function inline(text: string): ComponentChildren[] {
  const out: ComponentChildren[] = []
  const re = /`([^`\n]+)`|\*\*(\S(?:.*?\S)?)\*\*|(?<![\w*])\*([^\s*](?:[^*\n]*[^\s*])?)\*(?![\w*])|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g
  let at = 0
  for (const m of text.matchAll(re)) {
    if (m.index > at) out.push(text.slice(at, m.index))
    if (m[1] !== undefined) out.push(<code>{m[1]}</code>)
    else if (m[2] !== undefined) out.push(<b>{inline(m[2])}</b>)
    else if (m[3] !== undefined) out.push(<em>{inline(m[3])}</em>)
    else out.push(<a href={m[5]} target="_blank" rel="noreferrer noopener">{m[4]}</a>)
    at = m.index + m[0].length
  }
  if (at < text.length) out.push(text.slice(at))
  return out
}
const lines = (l: string[]) => l.flatMap((x, i) => (i ? [<br />, ...inline(x)] : inline(x)))

const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/
const FENCE = /^\s*(```+|~~~+)\s*([\w+#.-]*)/

function list(src: string[]): JSX.Element {
  const [, indent, mark] = src[0].match(ITEM)!
  const items: { text: string[]; sub: string[] }[] = []
  for (const l of src) {
    const m = l.match(ITEM)
    const item = items.at(-1)
    if (m && (m[1].length <= indent.length || !item)) items.push({ text: [m[3]], sub: [] })
    else if (item && (m || item.sub.length)) item.sub.push(l)
    else item?.text.push(l.trim())
  }
  const li = items.map((i) => <li>{lines(i.text)}{i.sub.length > 0 && list(i.sub)}</li>)
  return /\d/.test(mark) ? <ol start={parseInt(mark)}>{li}</ol> : <ul>{li}</ul>
}

export function Markdown({ text }: { text: string }) {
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
    else if (/^#{1,6}\s/.test(l)) { out.push(<h3>{inline(l.replace(/^#+\s*/, '').replace(/\s#+$/, ''))}</h3>); i++ }
    else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(l)) i++
    else if (ITEM.test(l)) {
      const part: string[] = []
      while (i < src.length && !FENCE.test(src[i])) {
        // A blank line ends the list, unless another item follows it.
        if (!src[i].trim()) { if (ITEM.test(src[i + 1] ?? '')) { i++; continue } break }
        part.push(src[i++])
      }
      out.push(list(part))
    } else {
      const part: string[] = []
      while (i < src.length && src[i].trim() && !FENCE.test(src[i]) && !ITEM.test(src[i]) && !/^#{1,6}\s/.test(src[i])) part.push(src[i++])
      out.push(<p>{lines(part)}</p>)
    }
  }
  return <div class="md">{out}</div>
}
