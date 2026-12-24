/** Wall-clock checks also run on resume; a suspended WebView must not revive expired content. */
export function watchWebAppExpiry(expiresAt: number, onExpired: () => void): () => void {
  let stopped = false
  let timer: number | undefined
  const remaining = expiresAt - Date.now()
  const deadline = performance.now() + remaining
  const stop = () => {
    stopped = true
    window.clearTimeout(timer)
    document.removeEventListener('visibilitychange', check)
    window.removeEventListener('focus', check)
  }
  const check = () => {
    if (stopped) return
    window.clearTimeout(timer)
    const left = Math.min(expiresAt - Date.now(), deadline - performance.now())
    if (!Number.isSafeInteger(expiresAt) || left <= 0) {
      stop()
      onExpired()
      return
    }
    timer = window.setTimeout(check, Math.min(left, 2_147_483_647))
  }
  document.addEventListener('visibilitychange', check)
  window.addEventListener('focus', check)
  check()
  return stop
}
