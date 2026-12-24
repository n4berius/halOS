// Draws what season.ts says: a decorated halo, a greeting under the name, and a few things that fall into
// the menu's empty space once and stay there. All of it is behind the text and out of the way of clicks.
import { useState } from 'preact/hooks'
import { seasonOn, type Season, type Today } from './season'

const wanted = () => { try { return localStorage.getItem('seasonal') !== 'off' } catch { return true } }
export const season = (): Today | null => (wanted() ? seasonOn(new Date()) : null)
/** The switch. This browser remembers it, like the dark theme. */
export function useSeasonal(changed: () => void): [boolean, (on: boolean) => void] {
  const [on, setOn] = useState(wanted)
  return [on, (v) => {
    try { localStorage.setItem('seasonal', v ? 'on' : 'off') } catch { /* private window */ }
    setOn(v)
    changed()
  }]
}

const FLAKE = 'M12 2v20M3.3 7l17.4 10M20.7 7L3.3 17M9 3.5l3 3 3-3M9 20.5l3-3 3 3'
const STAR = 'M12 2l2.6 7.4L22 12l-7.4 2.6L12 22l-2.6-7.4L2 12l7.4-2.6z'
const PETAL = 'M12 3c6 4 7 11 0 18-7-7-6-14 0-18z'
const LEAF = 'M20 3C9 3 4 8 4 15c0 2 .5 3.5 1 4.5C6 14 10 10 15 8 10 12 7.5 16 7 21c9 1 14-6 13-18z'
const BAT = 'M12 8l1.5-2 .8 3c2-2.5 5-3.5 8.700-3-2 1.5-2.5 4-2.300 6-2-1-3.700-.6-4.700 1-1.5-.8-3 .5-4 3-1-2.5-2.5-3.800-4-3-1-1.600-2.700-2-4.700-1C3.5 10 3 7.5 1 6c3.700-.5 6.700.5 8.700 3l.8-3z'
const PAPER = 'M7 4h7v14H7z'
const LANTERN = 'M9 1h6v2.5H9zM4 9.5C4 6.5 7 4.5 12 4.5s8 2 8 5-3 5-8 5-8-2-8-5zM9 15.5h6V17H9zM11 18h2v5h-2z'
const PI = 'M3 8c1-2.5 2-3 4-3h14v3h-4v8c0 1.5 1 2 2.5 1v2.5c-3 1.5-5.5.5-5.5-3V8h-4c0 5-.5 8.5-2.5 12H4.5C6.5 16 7 12.5 7 8c-1.5 0-2.5 0-4 0z'

interface Look { d: string; line?: boolean; colors: string[]; halo: string; dots?: string[]; spin?: boolean; sign?: string /* beside the greeting, if not the same */ }
const LOOKS: Record<Season, Look> = {
  holidays: { d: STAR, colors: ['#ffd479', '#fff1c9'], halo: '#3fae6b', dots: ['#ffd479', '#ff6b6b', '#8ba8ff', '#ff6b6b', '#ffd479'] },
  newyear: { d: PAPER, sign: STAR, colors: ['#ffd479', '#8ba8ff', '#ff8fb0', '#6fdcc0'], halo: '#ffd479', dots: ['#ff8fb0', '#8ba8ff', '#6fdcc0', '#8ba8ff', '#ff8fb0'], spin: true },
  lunar: { d: LANTERN, colors: ['#ff6b5e', '#ffb84d'], halo: '#ff6b5e', dots: ['#ffd479', '#ffd479', '#ffd479', '#ffd479', '#ffd479'] },
  pi: { d: PI, colors: ['#8ba8ff', '#6fdcc0'], halo: '#8ba8ff' },
  spring: { d: PETAL, colors: ['#ffb3cc', '#ffd6e4'], halo: '#ff9dbf', dots: ['#fff', '#ffd479', '#fff', '#ffd479', '#fff'], spin: true },
  autumn: { d: LEAF, colors: ['#e8873a', '#d9a13b', '#c65b3a'], halo: '#e8873a', spin: true },
  halloween: { d: BAT, colors: ['#ff9a3d', '#b79cff'], halo: '#ff9a3d' },
}
const look = (t: Today): Look => (t.snow ? { ...LOOKS.holidays, d: FLAKE, line: true, colors: ['#fff', '#cfdcff'] } : LOOKS[t.id])

/** The halo of the logo. Its lights sit on the ring, in the logo's own 64 by 64 space. */
export function Halo({ today }: { today: Today | null }) {
  const l = today && look(today)
  return (
    <g transform="rotate(-8 42 13)">
      <ellipse cx="42" cy="13" rx="15" ry="5.5" stroke={l?.halo ?? 'var(--halo)'} stroke-width="5.5" />
      {l?.dots?.map((c, i) => { const a = Math.PI * (0.02 + i * 0.24); return <circle key={i} cx={42 + 15 * Math.cos(a)} cy={13 + 5.5 * Math.sin(a)} r="3" fill={c} /> })}
    </g>
  )
}

const Piece = ({ l, color, size }: { l: Look; color: string; size: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill={l.line ? 'none' : color} stroke={l.line ? color : 'none'} stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d={l.d} /></svg>
)

export function Greeting({ today }: { today: Today }) {
  const l = look(today)
  return <p class="greet"><Piece l={{ ...l, d: l.sign ?? l.d }} color={l.colors[0]} size={14} />{today.text}</p>
}

// Scattered, but the same each time.
const spread = (i: number, by: number) => (i * by) % 1
function Pieces({ l, n, from, width }: { l: Look; n: number; from: number; width: number }) {
  return <>{Array.from({ length: n }, (_, i) => (
    <i key={i} style={{
      left: from + spread(i + 1, 0.618) * width + '%', top: ((i + 0.3 + spread(i + 1, 0.37) * 0.5) / n) * 100 + '%',
      '--late': (spread(i + 1, 0.73) * 9).toFixed(1) + 's', '--turn': l.spin ? Math.round(spread(i + 1, 0.41) * 360) + 'deg' : '0deg', opacity: 0.45 + spread(i + 1, 0.29) * 0.5,
    }}><Piece l={l} color={l.colors[i % l.colors.length]} size={9 + Math.round(spread(i + 1, 0.53) * 9)} /></i>
  ))}</>
}
/** Beside the names of the pages, and in the free space below them. */
export function Falling({ today }: { today: Today }) {
  const l = look(today)
  return <>
    <div class="fall side" aria-hidden="true"><Pieces l={l} n={9} from={80} width={13} /></div>
    <div class="fall" aria-hidden="true"><div><Pieces l={l} n={11} from={2} width={90} /></div></div>
  </>
}
