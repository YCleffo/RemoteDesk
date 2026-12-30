import { describe, expect, it } from 'vitest'
import { videoPolicy } from './desktop-media'

describe('adaptive desktop video', () => {
  const clear = { path: 'direct', rttMs: 75, packetLossPercent: 0.1, videoBufferMs: 60 } as const
  const congested = { ...clear, rttMs: 300 }
  it('does not switch profiles on a single bad reading or missing stats', () => {
    const policy = videoPolicy()
    expect(policy.observe(congested, 0)).toBe('balanced')
    expect(policy.observe(congested, 100)).toBe('balanced')
    expect(policy.observe(clear, 1000)).toBe('balanced')
    expect(policy.observe(congested, 2000)).toBe('balanced')
    expect(policy.observe(null, 3000)).toBe('balanced')
    expect(policy.observe(congested, 4000)).toBe('balanced')
    expect(policy.observe(congested, 8000)).toBe('balanced')
  })
  it('uses RTT, loss and buffering, then requires eight good samples for recovery', () => {
    for (const condition of [congested, { ...clear, packetLossPercent: 3.2 }, { ...clear, videoBufferMs: 260 }]) {
      const policy = videoPolicy()
      expect(policy.observe(condition, 0)).toBe('balanced')
      expect(policy.observe(condition, 1000)).toBe('economy')
      for (let i = 2; i <= 10; i++) expect(policy.observe({ path: 'unknown' }, i * 1000)).toBe('economy')
      for (let i = 11; i <= 17; i++) expect(policy.observe(clear, i * 1000)).toBe('economy')
      expect(policy.observe(clear, 18000)).toBe('balanced')
      expect(policy.observe(condition, 19000)).toBe('balanced')
      expect(policy.observe(condition, 20000)).toBe('balanced')
    }
  })
})
