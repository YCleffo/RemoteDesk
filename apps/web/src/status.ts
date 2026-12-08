export type ServerStatus = {
  service: 'remotedesk'
  status: 'ok'
} & ({ stage: 'identity'; remoteAccess: false } | { stage: 'desktop'; remoteAccess: true })

export function parseStatus(value: unknown): ServerStatus {
  if (typeof value !== 'object' || value === null) throw new Error('Invalid status')
  const s = value as Record<string, unknown>
  if (s.service === 'remotedesk' && s.status === 'ok') {
    if (s.stage === 'identity' && s.remoteAccess === false) return { service: s.service, status: s.status, stage: s.stage, remoteAccess: false }
    if (s.stage === 'desktop' && s.remoteAccess === true) return { service: s.service, status: s.status, stage: s.stage, remoteAccess: true }
  }
  throw new Error('Unexpected RemoteDesk API response')
}
