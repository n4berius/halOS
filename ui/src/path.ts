// What the pages put into the address of a request, and what they read from the address bar.
// Text from outside the page, such as the part after # in a link, must never choose where a request goes.

/** One part of an address in the bar, as text. One that can't be read stays as it is. */
function decoded(part: string): string {
  try { return decodeURIComponent(part) } catch { return part }
}

/** The address in the bar: #/models/downloads -> ['models', 'downloads'] */
export const parts = (hash: string): string[] => hash.replace(/^#\/?/, '').split('/').filter(Boolean).map(decoded)

/**
 * What a list holds under a name from the address bar. A plain `list[name]` also finds what every
 * list has without holding it, such as `constructor`, and a link could name that.
 */
export const own = <T>(list: Record<string, T>, name: string | undefined): T | undefined =>
  name !== undefined && Object.hasOwn(list, name) ? list[name] : undefined

/** The code that halOS makes for a change of its address: 32 hex digits. */
export const isKeepCode = (code: string): boolean => /^[0-9a-f]{32}$/.test(code)

/**
 * The path of a request, if each of its parts is a plain name. A part can't be empty, `.` or `..`, and
 * can't hold a slash, also not written as %2F: the browser or the server would go to another place.
 */
export function checked(path: string): string {
  const at = path.indexOf('?')
  const [way, rest] = at < 0 ? [path, ''] : [path.slice(0, at), path.slice(at)]
  const plain = (part: string) => {
    let name: string
    try { name = decodeURIComponent(part) } catch { return false }
    return name !== '' && name !== '.' && name !== '..' && !/[/\\\0-\x1f#?]/.test(name) && !/[\\\s#]/.test(part)
  }
  if (!way.startsWith('/') || !way.slice(1).split('/').every(plain) || rest.includes('#')) {
    throw new Error('This page asked halOS for something it doesn’t have.')
  }
  return way + rest
}
