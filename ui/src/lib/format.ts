/** Renders a `created_at`/`updated_at` column (unix seconds) as a local
 * date/time string. */
export function formatTimestamp(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleString()
}
