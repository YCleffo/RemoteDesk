import { describe, expect, it, vi } from 'vitest'
import { DiagnosticHttpError, pause, retryDelay } from './network-retry'
describe('bounded signaling recovery policy', () => {
  it('backs off transient failures and stops after three retries', () => {
    expect([1, 2, 3, 4].map(n => retryDelay(new TypeError('network'), n))).toEqual([300, 600, 1200, undefined])
    for (const code of [429, 502, 503, 504]) expect(retryDelay(new DiagnosticHttpError(code, null), 1)).toBe(300)
    expect(retryDelay(new DOMException('timeout', 'TimeoutError'), 1)).toBe(300)
  })
  it('does not retry authorization, protocol or non-transient server errors', () => {
    for (const code of [400, 401, 403, 404, 409, 500]) expect(retryDelay(new DiagnosticHttpError(code, null), 1)).toBeUndefined()
    expect(retryDelay(new SyntaxError('invalid JSON'), 1)).toBeUndefined()
  })
  it('respects short Retry-After and refuses long or unsupported values', () => {
    expect(retryDelay(new DiagnosticHttpError(503, '2'), 1)).toBe(2000)
    for (const value of ['6', '-1', 'invalid', 'Wed, 21 Oct 2030 07:28:00 GMT']) {
      expect(retryDelay(new DiagnosticHttpError(429, value), 1)).toBeUndefined()
    }
  })
  it('cancels a pending delay immediately and releases its timer', async () => {
    vi.useFakeTimers()
    try {
      const c = new AbortController()
      const wait = pause(5000, c.signal)
      const rejected = expect(wait).rejects.toBeDefined()
      c.abort()
      await rejected
      expect(vi.getTimerCount()).toBe(0)
    } finally { vi.useRealTimers() }
  })
})
