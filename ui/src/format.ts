export const num = (n: number, digits = 0) => n.toLocaleString('en-US', { maximumFractionDigits: digits })
export function bytes(n: number): string {
  if (n < 1e6) return num(n / 1e3) + ' KB'
  if (n < 1e9) return num(n / 1e6) + ' MB'
  if (n < 1e12) return num(n / 1e9, n < 1e11 ? 1 : 0) + ' GB'
  return num(n / 1e12, 2) + ' TB'
}
export const gib = (n: number) => num(n, 1) + ' GB'
/** 940, 40.1K, 1.2M */
export const short = (n: number) => n.toLocaleString('en-US', { notation: 'compact', maximumFractionDigits: 1 })
export function tokens(n: number): string {
  if (n >= 1e9) return num(n / 1e9, 1) + ' billion'
  if (n >= 1e6) return num(n / 1e6, 1) + ' million'
  return num(n)
}
/** Money. Small amounts keep two digits that say something. */
export function money(n: number, currency: string): string {
  const digits = !n || Math.abs(n) >= 1 ? 2 : Math.min(6, Math.max(2, 1 - Math.floor(Math.log10(Math.abs(n)))))
  try { return n.toLocaleString('en-US', { style: 'currency', currency, minimumFractionDigits: 2, maximumFractionDigits: digits }) } catch { return num(n, digits) + ' ' + currency }
}
const plural = (n: number, w: string) => n + ' ' + w + (n === 1 ? '' : 's')
export function duration(s: number): string {
  if (s < 60) return 'less than a minute'
  if (s < 3600) return plural(Math.round(s / 60), 'minute')
  if (s < 86400) return plural(Math.round(s / 3600), 'hour')
  return plural(Math.round(s / 86400), 'day')
}
export const date = (t: number) => new Date(t * 1000).toLocaleDateString('en-US', { day: 'numeric', month: 'short', year: 'numeric' })
/** A moment within some days: "Mon, 12:00 AM". Later ones get their date. */
export const moment = (t: number) => new Date(t * 1000).toLocaleString('en-US', { ...(t - Date.now() / 1000 < 6.5 * 86400 ? { weekday: 'short' } : { month: 'short', day: 'numeric' }), hour: 'numeric', minute: '2-digit' })
export function ago(t: number | null): string {
  if (!t) return 'Never'
  const s = Date.now() / 1000 - t
  if (s < 60) return 'Just now'
  if (s < 86400) return duration(s) + ' ago'
  return date(t)
}
export const plain = (n: number, w: string) => num(n) + ' ' + w + (n === 1 ? '' : 's')
/** An address halOS was told, by its settings or by another site, becomes a link only if it leads to a web page. */
export const web = (url: string | null | undefined) => (url && /^https?:\/\//i.test(url) ? url : undefined)
