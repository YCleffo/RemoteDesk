import { describe, expect, it } from 'vitest'
import { parseStatus } from './status'
describe('identity API contract', () => {
  const valid = { service: 'remotedesk', status: 'ok', stage: 'identity', remoteAccess: false }
  it('accepts the identity contract', () => expect(parseStatus(valid)).toEqual(valid))
  it('accepts attended desktop capability', () => {
    const desktop = { ...valid, stage: 'desktop', remoteAccess: true }
    expect(parseStatus(desktop)).toEqual(desktop)
  })
  it('rejects invalid input', () => expect(() => parseStatus(null)).toThrow())
  it('fails closed on remote access', () =>
    expect(() => parseStatus({ ...valid, remoteAccess: true })).toThrow())
})
