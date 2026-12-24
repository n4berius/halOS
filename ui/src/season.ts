// Which small seasonal touch the pages wear today, by the browser's own date. Widely known days only.
export type Season = 'holidays' | 'newyear' | 'lunar' | 'pi' | 'spring' | 'autumn' | 'halloween'
export interface Today { id: Season; text: string; snow: boolean /* it is winter here */ }

// Places south of the equator, where spring starts in September. The browser tells no more than its time zone.
const SOUTH = /^(Australia|Antarctica)\/|^Pacific\/(Auckland|Chatham|Fiji|Tongatapu|Apia|Noumea|Efate|Guadalcanal|Port_Moresby|Tahiti|Easter)|^America\/(Argentina\/|Buenos_Aires|Sao_Paulo|Bahia|Campo_Grande|Cuiaba|Fortaleza|Maceio|Recife|Santiago|Punta_Arenas|Montevideo|Asuncion|La_Paz|Lima)|^Africa\/(Johannesburg|Maseru|Mbabane|Harare|Maputo|Windhoek|Gaborone|Lusaka|Luanda|Blantyre)|^Indian\/(Mauritius|Reunion|Antananarivo|Mayotte)|^Atlantic\/(Stanley|South_Georgia)/

// The first day of the lunar year, from 2027 on. The browser's own Chinese calendar is a day late in 2027.
const LUNAR = [206, 126, 213, 203, 123, 211, 131, 219, 208, 128, 215, 204, 124, 212]
function lunar(d: Date) {
  const first = LUNAR[d.getFullYear() - 2027]
  if (!first) return false
  const days = Math.round((new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime() - new Date(d.getFullYear(), Math.floor(first / 100) - 1, first % 100).getTime()) / 864e5)
  return days >= 0 && days < 3
}

export function seasonOn(d: Date, zone = Intl.DateTimeFormat().resolvedOptions().timeZone): Today | null {
  const day = (d.getMonth() + 1) * 100 + d.getDate()
  const south = SOUTH.test(zone ?? '')
  const is = (id: Season, text: string): Today => ({ id, text, snow: id === 'holidays' && !south })
  if (day === 1231 || day <= 102) return is('newyear', 'Happy New Year')
  if (day >= 1218) return is('holidays', 'Happy holidays')
  if (lunar(d)) return is('lunar', 'Happy Lunar New Year')
  if (day === 314) return is('pi', 'Happy Pi Day')
  if (day >= 320 && day <= 322) return south ? is('autumn', 'Hello, autumn') : is('spring', 'Hello, spring')
  if (day >= 922 && day <= 924) return south ? is('spring', 'Hello, spring') : is('autumn', 'Hello, autumn')
  if (day >= 1029 && day <= 1031) return is('halloween', 'Happy Halloween')
  return null
}
