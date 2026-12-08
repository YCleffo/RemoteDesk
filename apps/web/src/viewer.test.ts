import { describe, expect, it } from 'vitest'
import { parseView, viewerState } from './viewer'
import { supportsOfflinePage } from './pwa'

describe('web shell', () => {
  it('only accepts known navigation destinations', () => {
    expect(parseView('#viewer')).toBe('viewer')
    expect(parseView('#diagnostics')).toBe('diagnostics')
    expect(parseView('#devices')).toBe('devices')
    expect(parseView('#unknown')).toBe('devices')
  })
  it('never reports a desktop session', () => {
    expect(viewerState(true, true, true)).toBe('ready')
    expect(viewerState(false, true, true)).toBe('sign-in')
    expect(viewerState(true, false, true)).toBe('offline')
    expect(viewerState(true, true, false)).toBe('unavailable')
  })
  it('only enables service workers in secure production builds', () => {
    expect(supportsOfflinePage(true,true,true)).toBe(true)
    expect(supportsOfflinePage(false,true,true)).toBe(false)
    expect(supportsOfflinePage(true,false,true)).toBe(false)
    expect(supportsOfflinePage(true,true,false)).toBe(false)
  })
})
