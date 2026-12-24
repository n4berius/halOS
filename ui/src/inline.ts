// The marks inside one line of a chat reply: code, bold, italic and links. No elements here, so
// that dev/markdown_test.mjs can try it without a browser.
export type Piece = string | { kind: 'code'; text: string } | { kind: 'link'; text: string; to: string } | { kind: 'bold'; inside: Piece[] } | { kind: 'italic'; inside: Piece[] }

/** A longer line is shown as it is. Looking for marks takes four times as long for a line twice as long, and a reply is read again for each new word. */
export const LONGEST = 5000

// The words of a link are at most 300 characters, so that a line of open brackets is read quickly too.
const MARKS = /`([^`\n]+)`|\*\*(\S(?:.*?\S)?)\*\*|(?<![\w*])\*([^\s*](?:[^*\n]*[^\s*])?)\*(?![\w*])|\[([^\]\n]{1,300})\]\((https?:\/\/[^\s)]+)\)/g

export function pieces(text: string): Piece[] {
  if (text.length > LONGEST) return [text]
  const out: Piece[] = []
  let at = 0
  for (const m of text.matchAll(MARKS)) {
    if (m.index > at) out.push(text.slice(at, m.index))
    if (m[1] !== undefined) out.push({ kind: 'code', text: m[1] })
    else if (m[2] !== undefined) out.push({ kind: 'bold', inside: pieces(m[2]) })
    else if (m[3] !== undefined) out.push({ kind: 'italic', inside: pieces(m[3]) })
    else out.push({ kind: 'link', text: m[4], to: m[5] })
    at = m.index + m[0].length
  }
  if (at < text.length) out.push(text.slice(at))
  return out
}
