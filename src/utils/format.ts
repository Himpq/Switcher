/** 2h14m / 4d02h / 38m */
export function formatCountdown(ms: number): string {
  if (ms <= 0) return '即将重置'
  const totalMin = Math.floor(ms / 60_000)
  if (totalMin < 1) return '<1m'
  if (totalMin < 60) return `${totalMin}m`
  const h = Math.floor(totalMin / 60)
  if (h < 24) return `${h}h${String(totalMin % 60).padStart(2, '0')}m`
  const d = Math.floor(h / 24)
  return `${d}d${String(h % 24).padStart(2, '0')}h`
}

/** 14:09:32 */
export function formatClock(ts: number): string {
  const d = new Date(ts)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

/** 刚刚 / 3m前 / 2h前 / 2d前 */
export function formatAgoShort(ts: number, now: number): string {
  const min = Math.floor(Math.max(0, now - ts) / 60_000)
  if (min < 1) return '刚刚'
  if (min < 60) return `${min}m前`
  const h = Math.floor(min / 60)
  if (h < 24) return `${h}h前`
  return `${Math.floor(h / 24)}d前`
}
