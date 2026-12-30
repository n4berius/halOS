// The size of a new picture. halosd checks it again (size_in in crates/halosd/src/addons/images.rs), with
// the same limits for every model.
export const SHORTEST = 256
export const LONGEST = 2048
export const STEP = 16
export const MOST_DOTS = 1536 * 1024

/** Why this size can't be made, or nothing when it can. */
export function sizeProblem(width: string, height: string) {
  const sides = [width, height].map((s) => Number(s.trim() || NaN))
  if (sides.some((n) => !Number.isInteger(n) || n < SHORTEST || n > LONGEST)) return `Width and height are numbers from ${SHORTEST} to ${LONGEST}.`
  const off = sides.find((n) => n % STEP)
  if (off) return `Width and height go in steps of ${STEP}. Try ${Math.round(off / STEP) * STEP} instead of ${off}.`
  if (sides[0] * sides[1] > MOST_DOTS) return 'That is too large. Together there are at most as many dots as in 1536 × 1024.'
  return ''
}
