export type View = 'devices' | 'viewer' | 'diagnostics'
export function parseView(hash: string): View {
  switch (hash) {
    case '#viewer': return 'viewer'
    case '#diagnostics': return 'diagnostics'
    default: return 'devices'
  }
}
export function viewerState(account: boolean, online: boolean, apiAvailable: boolean): 'sign-in' | 'offline' | 'unavailable' | 'ready' {
  if (!online) return 'offline'
  if (!apiAvailable) return 'unavailable'
  if (!account) return 'sign-in'
  return 'ready'
}
