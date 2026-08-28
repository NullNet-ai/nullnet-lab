/** Renders a `created_at`/`updated_at` column (unix seconds) as a local
 * date/time string. */
export function formatTimestamp(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleString()
}

/** Renders a byte count as GB with one decimal place, e.g. `7.4 GB`. */
export function formatGb(bytes: number): string {
  return `${(bytes / 1024 / 1024 / 1024).toFixed(1)} GB`
}

/** Renders a duration in seconds as `1d 2h`/`3h 4m`/`5m` (coarsest two
 * units — plenty of precision for "how long has this been up"). */
export function formatUptime(seconds: number): string {
  const days = Math.floor(seconds / 86400)
  const hours = Math.floor((seconds % 86400) / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)

  if (days > 0) return `${days}d ${hours}h`
  if (hours > 0) return `${hours}h ${minutes}m`
  return `${minutes}m`
}
