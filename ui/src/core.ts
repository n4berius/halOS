// The living core on the sign-in page: a sphere of light that looks different for every model and
// moves as much as the machine works. Drawn on a canvas, with nothing from elsewhere.

export interface Pulse {
  name: string // the look follows from this alone, so a model always looks the same
  state: 'ready' | 'loading' | 'asleep' | 'off' | 'unknown' // unknown: this visitor isn't told
  size: number | null // billions of parameters: the more, the larger the core
  tps: number
  running: number
  waiting: number
  folding?: boolean // Folding@home has the graphics chip: a protein folds in the middle instead
}
type Point = [number, number, number]

function hash(s: string) {
  let h = 2166136261
  for (const c of s) h = Math.imul(h ^ c.charCodeAt(0), 16777619)
  return h >>> 0
}
function random(a: number) {
  return () => {
    a = (a + 0x6D2B79F5) | 0
    let t = Math.imul(a ^ (a >>> 15), 1 | a)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const HUES = [40, 190, 265, 150, 335, 215, 18, 95]
// Colour by family, shape by the whole name.
const FAMILY: Record<string, number> = { qwen: 40, nemochonk: 150, hy: 190, swift: 335, inkling: 265, decider: 215, halos: 220 }
function hueOf(name: string) {
  const family = (name.split('/').pop()!.match(/^[a-z]+/i)?.[0] ?? name).toLowerCase()
  return FAMILY[family] ?? HUES[hash(family) % HUES.length]
}

const at = (lat: number, lon: number, r: number): Point => [r * Math.cos(lat) * Math.cos(lon), r * Math.sin(lat), r * Math.cos(lat) * Math.sin(lon)]
/** A point of a circle of radius r, tipped by tx and tz. */
function circle(r: number, tx: number, tz: number, a: number): Point {
  const x = r * Math.cos(a), z = r * Math.sin(a)
  const y1 = -z * Math.sin(tx), z1 = z * Math.cos(tx)
  return [x * Math.cos(tz) - y1 * Math.sin(tz), x * Math.sin(tz) + y1 * Math.cos(tz), z1]
}

export function look(name: string) {
  const R = random(hash(name))
  const pick = (a: number, b: number) => a + Math.floor(R() * (b - a + 1))
  // Traces on the shell: along a parallel, a sharp turn, along a meridian, and on.
  const traces: Point[][] = []
  const sym = pick(2, 5), n = pick(10, 16), reach = 0.5 + R() * 0.6, step = 0.18 + R() * 0.3
  for (let i = 0; i < n; i++) {
    let lat = (R() - 0.5) * 2.4, lon = (R() * 6.283) / sym, flat = R() < 0.5
    const r = 0.86 + R() * 0.14, path = [[lat, lon]]
    for (let k = pick(3, 6); k--;) {
      const d = (R() < 0.5 ? -1 : 1) * step * (0.5 + R() * reach * 2)
      for (let j = 1; j <= 5; j++) {
        if (flat) lon += d / 5
        else lat = Math.max(-1.45, Math.min(1.45, lat + d / 5))
        path.push([lat, lon])
      }
      flat = !flat
    }
    for (let s = 0; s < sym; s++) traces.push(path.map((p) => at(p[0], p[1] + (s * 6.283) / sym, r)))
  }
  const rings = Array.from({ length: pick(3, 5) }, () => {
    const r = 0.55 + R() * 0.55, tx = (R() - 0.5) * 2.6, tz = (R() - 0.5) * 2.6, parts = pick(1, 5), gap = 0.15 + R() * 0.6
    const spin = (R() < 0.5 ? -1 : 1) * (0.25 + R() * 0.8)
    const arcs = Array.from({ length: parts }, (_, p) => {
      const from = (p * 6.2832) / parts, len = 6.2832 / parts - (parts > 1 ? gap : 0), m = Math.max(6, Math.ceil(len * 14))
      return Array.from({ length: m + 1 }, (_, i) => circle(r, tx, tz, from + (len * i) / m))
    })
    const count = R() < 0.55 ? pick(24, 72) : 0
    const ticks = Array.from({ length: count }, (_, i): Point[] => {
      const p = circle(r, tx, tz, (i * 6.2832) / count)
      return [p, p.map((v) => v * (i % 6 ? 1.05 : 1.1)) as Point]
    })
    return { r, tx, tz, spin, arcs, ticks }
  })
  const ns = pick(7, 19)
  const spokes = Array.from({ length: ns }, (_, i): Point => {
    const y = 1 - (2 * (i + 0.5)) / ns, a = i * 2.39996 + R(), q = Math.sqrt(1 - y * y)
    return [q * Math.cos(a), y, q * Math.sin(a)]
  })
  const sparks = Array.from({ length: 110 }, () => ({ p: at(Math.asin(R() * 2 - 1), R() * 6.283, 0.2 + R() * 0.95), t: R() * 6.283 }))
  return { hue: hueOf(name), traces, rings, spokes, sparks, iris: pick(3, 8), tilt: (R() - 0.5) * 0.7 }
}

// Half size at 8 billion parameters, all of it at 200 billion. By ratio, so that 20 and 35 billion
// still look different. A size nobody states is drawn in between.
export const scaleOf = (size: number | null) => (size === null ? 0.8 : Math.max(0.5, Math.min(1.05, 0.5 + (0.55 * Math.log(size / 8)) / Math.log(25))))

// ---- The protein, while Folding@home works -------------------------------------------------------------

const RESIDUES = 150
/** One chain twice: folded into helices and strands packed into a ball, and loose. */
function protein() {
  const R = random(hash('protein'))
  const folded: Point[] = [], loose: Point[] = []
  // Six stretches that cross the ball, each a helix or a flat zigzag, joined by their ends.
  const ends: Point[] = [[-.55, -.5, .1], [-.2, .55, .35], [.15, -.55, .3], [.5, .45, .05], [.3, -.4, -.4], [-.15, .45, -.35], [-.5, -.25, -.3]]
  const each = RESIDUES / 6
  for (let i = 0; i < RESIDUES; i++) {
    const s = Math.min(5, Math.floor(i / each)), f = (i - s * each) / each, a = ends[s], b = ends[s + 1]
    const d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]], len = Math.hypot(...d), u = d.map((v) => v / len)
    const n = [u[2], 0, -u[0]], nl = Math.hypot(...n) || 1, e1 = n.map((v) => v / nl)
    const e2 = [u[1] * e1[2] - u[2] * e1[1], u[2] * e1[0] - u[0] * e1[2], u[0] * e1[1] - u[1] * e1[0]]
    const helix = s % 2 === 0, turn = i * 1.75, wide = helix ? .15 * Math.min(1, Math.sin(Math.PI * f) * 3) : .045
    const x = Math.cos(turn) * wide, y = helix ? Math.sin(turn) * wide : (i % 2 ? .02 : -.02)
    folded.push([0, 1, 2].map((k) => (a[k] + d[k] * f + e1[k] * x + e2[k] * y) * 1.05) as Point)
  }
  // Loose: a wide, slow wander.
  const at: Point = [0, 0, 0], v: Point = [R() - .5, R() - .5, R() - .5]
  for (let i = 0; i < RESIDUES; i++) {
    for (let k = 0; k < 3; k++) { v[k] = v[k] * .9 + (R() - .5) * .45 - at[k] * .035; at[k] += v[k] * .11 }
    loose.push([...at])
  }
  const far = Math.max(...loose.map((p) => Math.hypot(...p)))
  return { folded, loose: loose.map((p) => p.map((x) => x / far) as Point) }
}
const ease = (x: number) => { const t = Math.max(0, Math.min(1, x)); return t * t * (3 - 2 * t) }

/** Draws on the canvas until stop(). `pulse` is asked at every picture for what the machine does. */
export function startCore(cv: HTMLCanvasElement, pulse: () => Pulse, speed: (tps: number) => void) {
  const ctx = cv.getContext('2d')
  if (!ctx) return () => {}
  const reduce = matchMedia('(prefers-reduced-motion: reduce)')
  let made = '', looks = look(''), painted = '', dark = true
  let col = { line: '', hot: '' }
  const sprite = document.createElement('canvas')
  sprite.width = sprite.height = 64
  let energy = 0.1, spin = 0, ringT = 0, clock = 0, flow = 0, tps = 0, told = -1, stillOf = '', grown = 0
  let pulses: { s: number; f: number }[] = []
  let ca = 1, sa = 0, cb = 1, sb = 0, S = 1, C = 0

  const colors = (off: boolean) => {
    const h = looks.hue, s = off ? 6 : dark ? 95 : 80
    col = { line: `hsl(${h} ${s}% ${dark ? 58 : 42}%)`, hot: `hsl(${h} ${s}% ${dark ? 80 : 34}%)` }
    const g = sprite.getContext('2d')!, gr = g.createRadialGradient(32, 32, 0, 32, 32, 32)
    gr.addColorStop(0, `hsla(${h}, ${s}%, ${dark ? 92 : 36}%, 1)`)
    gr.addColorStop(0.18, `hsla(${h}, ${s}%, ${dark ? 68 : 45}%, .7)`)
    gr.addColorStop(1, `hsla(${h}, ${s}%, 50%, 0)`)
    g.clearRect(0, 0, 64, 64)
    g.fillStyle = gr
    g.fillRect(0, 0, 64, 64)
    cv.parentElement?.style.setProperty('--accent', col.line)
  }
  const proj = (p: Point) => {
    const x = p[0] * ca - p[2] * sa, z = p[0] * sa + p[2] * ca, y = p[1] * cb - z * sb, z2 = p[1] * sb + z * cb, k = 2.9 / (2.9 - z2)
    return [C + x * S * k, C + y * S * k, z2, k]
  }
  const glow = (x: number, y: number, r: number, a: number) => {
    ctx.globalAlpha = Math.max(0, Math.min(1, a))
    ctx.drawImage(sprite, x - r, y - r, r * 2, r * 2)
  }
  const lines = (list: Point[][], width: number, alpha: number) => { // in two depths: far faint, near bright
    const far = new Path2D(), near = new Path2D()
    for (const l of list) {
      let a = proj(l[0])
      for (let i = 1; i < l.length; i++) {
        const b = proj(l[i]), t = a[2] + b[2] > 0 ? near : far
        t.moveTo(a[0], a[1])
        t.lineTo(b[0], b[1])
        a = b
      }
    }
    ctx.lineWidth = width
    ctx.globalAlpha = alpha * 0.32
    ctx.stroke(far)
    ctx.globalAlpha = Math.min(1, alpha)
    ctx.stroke(near)
  }

  const chain = protein()
  let time = 0
  // Loose, folding from one end to the other, held, and let go again.
  const fold = (dt: number, isDark: boolean) => {
    clock += dt
    time = (time + dt) % 16
    const w = cv.width, px = w / 600
    C = w / 2
    S = w * .36
    ca = Math.cos(clock * .28)
    sa = Math.sin(clock * .28)
    const tilt = .35 + Math.sin(clock * .21) * .15
    cb = Math.cos(tilt)
    sb = Math.sin(tilt)
    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.globalCompositeOperation = 'source-over'
    ctx.clearRect(0, 0, w, w)
    const hue = (i: number) => 215 - (i / RESIDUES) * 215 // blue at one end to red at the other, as proteins are usually drawn
    const pts = chain.folded.map((f, i) => {
      const late = (i / RESIDUES) * 4
      const t = time < 13 ? ease((time - 1.5 - late) / 4) : 1 - ease((time - 13) / 2.6)
      const l = chain.loose[i], j = (1 - t) * .045 + .006
      return proj([0, 1, 2].map((k) => l[k] + (f[k] - l[k]) * t + Math.sin(clock * 2.3 + i * 1.7 + k * 2) * j) as Point)
    })
    // a faint shell, as round the other core
    ctx.strokeStyle = isDark ? 'hsl(190 40% 60%)' : 'hsl(190 40% 40%)'
    ctx.lineWidth = 1.4 * px
    for (let i = 0; i < 2; i++) {
      ctx.globalAlpha = .28
      ctx.beginPath()
      for (let j = 0; j <= 90; j++) {
        const q = proj(circle(1.14, 1.2 + i * 1.3, .5 - i, (j / 90) * 6.2832 + clock * (i ? -.3 : .2)))
        if (j) ctx.lineTo(q[0], q[1])
        else ctx.moveTo(q[0], q[1])
      }
      ctx.stroke()
    }
    ctx.lineCap = ctx.lineJoin = 'round'
    const order = pts.map((_, i) => i).slice(1).sort((a, b) => pts[a][2] + pts[a - 1][2] - pts[b][2] - pts[b - 1][2])
    for (const i of order) { // far first
      const a = pts[i - 1], b = pts[i], deep = Math.max(0, Math.min(1, (b[2] + 1) / 2))
      ctx.globalAlpha = .35 + deep * .65
      ctx.strokeStyle = `hsl(${hue(i)} ${isDark ? 85 : 70}% ${isDark ? 40 + deep * 28 : 56 - deep * 16}%)`
      ctx.lineWidth = (7 + deep * 11) * px * b[3]
      ctx.beginPath()
      ctx.moveTo(a[0], a[1])
      ctx.lineTo(b[0], b[1])
      ctx.stroke()
    }
    ctx.globalAlpha = 1
  }

  const draw = (dt: number) => {
    const now = pulse()
    const off = now.state === 'off', asleep = now.state === 'asleep', loading = now.state === 'loading'
    const isDark = document.documentElement.classList.contains('dark')
    if (now.name !== made) {
      made = now.name
      looks = look(made)
      pulses = []
      painted = ''
    }
    if (painted !== `${off} ${isDark}`) {
      dark = isDark
      painted = `${off} ${isDark}`
      colors(off)
    }
    if (now.folding) return fold(dt, isDark)
    const calm = 1 - Math.exp(-dt * 2.2)
    const target = off ? 0 : asleep ? 0.03 : loading ? 0.35 : now.running ? Math.min(1, 0.35 + now.running * 0.12 + now.tps / 250 + now.waiting * 0.02) : 0.1
    energy += (target - energy) * calm
    tps += (now.tps - tps) * calm
    clock += dt
    spin += dt * (off ? 0.03 : 0.09 + energy * 0.5)
    ringT += dt * (off ? 0.02 : 0.15 + energy * 1.5)
    flow += dt * (0.2 + energy * 1.4)

    grown = grown ? grown + (scaleOf(now.size) - grown) * calm : scaleOf(now.size)
    const w = cv.width, px = w / 600 / Math.sqrt(grown)
    const breathe = 1 + Math.sin(clock * (1.1 + energy * 3)) * (0.012 + energy * 0.018)
    C = w / 2
    S = w * 0.34 * breathe
    ca = Math.cos(spin)
    sa = Math.sin(spin)
    const tilt = 0.32 + looks.tilt + Math.sin(clock * 0.21) * 0.12
    cb = Math.cos(tilt)
    sb = Math.sin(tilt)
    ctx.globalCompositeOperation = 'source-over'
    ctx.setTransform(1, 0, 0, 1, 0, 0)
    ctx.clearRect(0, 0, w, w)
    ctx.setTransform(grown, 0, 0, grown, C * (1 - grown), C * (1 - grown))
    ctx.globalCompositeOperation = dark ? 'lighter' : 'source-over'
    const lum = (off ? 0.45 : asleep ? 0.4 : 0.62 + energy * 0.5) * (dark ? 1 : 1.35)
    glow(C, C, w * 0.46, off ? 0.06 : (dark ? 0.12 : 0.07) + energy * 0.14)
    ctx.strokeStyle = col.line
    ctx.lineCap = 'round'
    // Loading builds the shell up piece by piece.
    const built = loading ? (clock * 0.28) % 1.15 : 1
    lines(looks.traces.slice(0, Math.ceil(looks.traces.length * Math.min(1, built))), 1.1 * px, lum * 0.75)
    // lights running along the traces
    const lit = off || asleep ? 0 : Math.round(10 + energy * 55)
    for (let i = 0; i < lit; i++) {
      const t = looks.traces[(i * 7) % looks.traces.length]
      const f = ((flow * (0.5 + (i % 5) * 0.18) + i * 0.137) % 1) * (t.length - 1), k = f | 0, m = f - k, a = t[k], b = t[k + 1] || a
      const q = proj([a[0] + (b[0] - a[0]) * m, a[1] + (b[1] - a[1]) * m, a[2] + (b[2] - a[2]) * m])
      glow(q[0], q[1], (5 + energy * 6) * px * q[3], (q[2] > 0 ? 0.95 : 0.3) * (dark ? 1 : 0.8))
    }
    // gyroscope rings
    for (const r of looks.rings) {
      const a = ringT * r.spin, c = Math.cos(a), s = Math.sin(a)
      const turn = (p: Point): Point => [p[0] * c - p[2] * s, p[1], p[0] * s + p[2] * c]
      lines(r.arcs.map((l) => l.map(turn)), 2 * px, lum)
      if (r.ticks.length) lines(r.ticks.map((l) => l.map(turn)), px, lum * 0.8)
    }
    // spokes, with pulses going out as words come
    if (!off) {
      lines(looks.spokes.map((d) => [d.map((v) => v * 0.17) as Point, d.map((v) => v * (0.62 + 0.3 * energy)) as Point]), 0.8 * px, 0.18 + energy * 0.35)
      for (let due = Math.min(tps / 6, 40) * dt; due > 0; due -= 1) if (Math.random() < due) pulses.push({ s: (Math.random() * looks.spokes.length) | 0, f: 0 })
    }
    pulses = pulses.filter((p) => (p.f += dt * 1.4) < 1).slice(-70)
    for (const p of pulses) {
      const d = looks.spokes[p.s]
      for (let j = 0; j < 4; j++) {
        const f = 0.17 + (p.f - j * 0.035) * 0.95
        if (f < 0.17) break
        const q = proj([d[0] * f, d[1] * f, d[2] * f])
        glow(q[0], q[1], (9 - j * 1.6) * px * q[3], (1 - p.f) * (1 - j * 0.22))
      }
    }
    if (!off) for (const k of looks.sparks) {
      const q = proj(k.p)
      glow(q[0], q[1], 3.2 * px * q[3], 0.25 + 0.5 * Math.max(0, Math.sin(clock * (1 + energy * 3) + k.t)))
    }
    // one comet for each request in progress
    for (let i = 0; i < Math.min(now.running, 8); i++) {
      const r = looks.rings[i % looks.rings.length], way = i % 2 ? -1 : 1, head = ringT * 1.3 * way + i * 2.4
      for (let j = 0; j < 16; j++) {
        const q = proj(circle(r.r, r.tx, r.tz, head - j * 0.055 * way))
        glow(q[0], q[1], (15 - j * 0.75) * px * q[3], (1 - j / 16) * (q[2] > 0 ? 1 : 0.45))
      }
    }
    // those waiting queue up outside, in a slow orbit
    ctx.globalCompositeOperation = 'source-over'
    ctx.strokeStyle = col.hot
    for (let i = 0; i < Math.min(now.waiting, 16); i++) {
      const a = -1.57 + i * 0.17 + Math.sin(clock * 0.4) * 0.25, x = C + Math.cos(a) * w * 0.455, y = C + Math.sin(a) * w * 0.455
      glow(x, y, 13 * px, 0.5)
      ctx.globalAlpha = 0.9
      ctx.lineWidth = 1.6 * px
      ctx.beginPath()
      ctx.arc(x, y, (5 + Math.sin(clock * 3 - i * 0.6)) * px, 0, 6.3)
      ctx.stroke()
    }
    // the heart: a ring with turning blades
    const R0 = w * 0.052 * breathe
    glow(C, C, w * (0.075 + energy * 0.06), off ? 0.15 : 0.75)
    for (let k = 0; k < 2; k++) {
      const m = looks.iris + k * 2, a0 = ringT * (k ? -1.4 : 1), rr = R0 * (1 + k * 0.55)
      ctx.lineWidth = (k ? 1.4 : 3) * px
      ctx.globalAlpha = off ? 0.4 : 0.95
      for (let i = 0; i < m; i++) {
        const a = a0 + (i * 6.2832) / m
        ctx.beginPath()
        ctx.arc(C, C, rr, a, a + (6.2832 / m) * 0.68)
        ctx.stroke()
      }
    }
    ctx.globalAlpha = 1
    const shown = Math.round(tps)
    if (shown !== told) speed((told = shown))
  }

  const size = () => {
    const n = Math.round(cv.clientWidth * Math.min(devicePixelRatio || 1, 1.6))
    if (n && (n !== cv.width || n !== cv.height)) {
      cv.width = cv.height = n
      stillOf = ''
    }
  }
  let last = 0, frame = 0
  const tick = (t: number) => {
    frame = requestAnimationFrame(tick)
    if (t - last < 32) return
    const dt = Math.min(0.05, (t - last) / 1000)
    last = t
    size()
    if (!reduce.matches) return draw(dt)
    // Without motion: one picture, and a new one only when something changed.
    const key = JSON.stringify(pulse()) + document.documentElement.classList.contains('dark')
    if (key === stillOf) return
    stillOf = key
    time = 10 // folding: the folded shape
    for (let i = 0; i < 60; i++) draw(0.05)
  }
  frame = requestAnimationFrame(tick)
  return () => cancelAnimationFrame(frame)
}
