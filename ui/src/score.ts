// How sure a score is, and how long something takes. No elements here, so that `npm test` can read it.

/** Half the width of the 95% interval (Wilson) of a score, in points. */
export function margin(right: number, done: number): number {
  if (!done) return 100
  const z = 1.96
  const p = right / done
  return Math.round((100 * z * Math.sqrt((p * (1 - p)) / done + (z * z) / (4 * done * done))) / (1 + (z * z) / done))
}

/** "40 min", "2 h 30 min", "5 days". */
export function took(seconds: number): string {
  if (seconds >= 48 * 3600) return Math.round(seconds / 86400) + ' days'
  const minutes = Math.max(1, Math.round(seconds / 60))
  if (minutes < 90) return minutes + ' min'
  const rounded = Math.round(minutes / 10) * 10
  return Math.floor(rounded / 60) + ' h' + (rounded % 60 ? ` ${rounded % 60} min` : '')
}
