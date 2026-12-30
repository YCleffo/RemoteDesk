import { networkInterfaces } from 'node:os'
import assert from 'node:assert/strict'

// The LAN smoke/load checks target only this machine's explicit Compose
// binding. Do not let an unrelated production origin receive test traffic.
export function localHTTPS() {
  const origin = process.env.REMOTEDESK_HTTPS_ORIGIN
  const ip = process.env.REMOTEDESK_LAN_IP
  assert.ok(ip && origin, 'Set the LAN Compose environment first')
  const url = new URL(origin)
  assert.ok(url.origin === origin && url.protocol === 'https:' && url.hostname === ip &&
    Number(url.port || 443) === Number(process.env.REMOTEDESK_HTTPS_PORT || 8443), 'Expected exact local HTTPS binding')
  assert.ok(Object.values(networkInterfaces()).flat().some(n=>n.family==='IPv4' && n.address===ip), 'Expected a local IPv4 address')
  return origin
}
