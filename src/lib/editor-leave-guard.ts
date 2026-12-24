/** One active editor owns leave confirmation across views, sessions and windows. */
type LeaveGuard = (proceed: () => void, cancel: () => void) => void
let activeGuard: LeaveGuard | null = null
let proceeding = 0

export function registerEditorLeaveGuard(guard: LeaveGuard): () => void {
  activeGuard = guard
  return () => { if (activeGuard === guard) activeGuard = null }
}

export function requestEditorLeave<T>(action: () => T | Promise<T>): Promise<T | undefined> {
  return new Promise((resolve, reject) => {
    const proceed = () => {
      proceeding += 1
      try { Promise.resolve(action()).then(resolve, reject) } catch (error) { reject(error) }
      finally { proceeding -= 1 }
    }
    if (activeGuard && proceeding === 0) activeGuard(proceed, () => resolve(undefined))
    else proceed()
  })
}
