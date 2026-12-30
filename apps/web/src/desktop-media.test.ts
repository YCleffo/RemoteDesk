import { describe, expect, it } from 'vitest'
import { videoPolicy } from './desktop-media'

describe('adaptive desktop video', () => {
  const clear = { path: 'direct', rttMs: 75, packetLossPercent: 0.1, videoBufferMs: 60 } as const
  const congested = { ...clear, rttMs: 300 }
  it('does not switch profiles on a single bad reading or missing stats', () => {
    const policy = videoPolicy()
    expect(policy.observe(congested, 0)).toBe('detail')
    expect(policy.observe(congested, 100)).toBe('detail')
    expect(policy.observe(clear, 1000)).toBe('detail')
    expect(policy.observe(congested, 2000)).toBe('detail')
    expect(policy.observe(null, 3000)).toBe('detail')
    expect(policy.observe(congested, 4000)).toBe('detail')
    expect(policy.observe(congested, 8000)).toBe('detail')
  })
  it('keeps full detail on a stable distant path with a large requested buffer', () => {
    const policy = videoPolicy()
    for (let i = 0; i < 20; i++) {
      expect(policy.observe({ ...clear, rttMs: 290, videoBufferMs: 255 }, i * 1000, 0, 250)).toBe('detail')
    }
  })
  it('lowers one step at a time and requires eight good samples per recovery step', () => {
    for (const condition of [congested, { ...clear, packetLossPercent: 3.2 }, { ...clear, videoBufferMs: 260 },
      { ...clear, fps: 30, videoDecodeMs: 33 }]) {
      const policy = videoPolicy()
      policy.observe(clear, -1000)
      expect(policy.observe(condition, 0)).toBe('detail')
      expect(policy.observe(condition, 1000)).toBe('balanced')
      for (let i = 2; i <= 8; i++) expect(policy.observe(condition, i * 1000)).toBe('balanced')
      expect(policy.observe(condition, 9000)).toBe('economy')
      for (let i = 10; i <= 18; i++) expect(policy.observe({ path: 'unknown' }, i * 1000)).toBe('economy')
      for (let i = 19; i <= 25; i++) expect(policy.observe(clear, i * 1000)).toBe('economy')
      expect(policy.observe(clear, 26000)).toBe('balanced')
      expect(policy.observe(condition, 27000)).toBe('balanced')
      for (let i = 28; i <= 34; i++) expect(policy.observe(clear, i * 1000)).toBe('balanced')
      expect(policy.observe(clear, 35000)).toBe('detail')
    }
  })
  it('applies sustained server pressure only to relayed media and recovers after it clears', () => {
    const policy = videoPolicy()
    const relay = { ...clear, path: 'relay' as const }
    for (let i = 0; i < 8; i++) expect(policy.observe(clear, i * 1000, 2)).toBe('detail')
    expect(policy.observe(relay, 8000, 1)).toBe('detail')
    for (let i = 9; i <= 18; i++) expect(policy.observe(relay, i * 1000, 1)).toBe('balanced')
    expect(policy.observe(relay, 19000, 2)).toBe('balanced')
    expect(policy.observe(relay, 20000, 2)).toBe('economy')
    for (let i = 21; i <= 36; i++) policy.observe(relay, i * 1000)
    expect(policy.current()).toBe('detail')
  })
})
