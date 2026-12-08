// Read-only signaling retry policy. Mutations are never replayed.
export class DiagnosticHttpError extends Error {
  constructor(public readonly status: number, public readonly retryAfter: string | null) {
    super('HTTP ' + status)
  }
}
export function retryDelay(error: unknown, attempt: number): number | undefined {
  if (attempt < 1 || attempt > 3) return undefined
  if (error instanceof DiagnosticHttpError) {
    if (![429, 502, 503, 504].includes(error.status)) return undefined
    const raw = error.retryAfter
    if (raw !== null) {
      // Do not retry sooner than an advertised delay. Long or unsupported
      // Retry-After values terminate this bounded diagnostic.
      if (!/^\d+$/.test(raw)) return undefined
      const seconds = Number(raw)
      if (!Number.isSafeInteger(seconds) || seconds > 5) return undefined
      return Math.max(seconds * 1000, 300 * 2 ** (attempt - 1))
    }
    return 300 * 2 ** (attempt - 1)
  }
  if (error instanceof TypeError || (error instanceof DOMException && error.name === 'TimeoutError')) {
    return 300 * 2 ** (attempt - 1)
  }
  return undefined
}
export function pause(ms: number, signal: AbortSignal): Promise<void> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    const stop = () => {
      clearTimeout(timer)
      signal.removeEventListener('abort', stop)
      reject(signal.reason)
    }
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', stop)
      resolve()
    }, ms)
    signal.addEventListener('abort', stop, { once: true })
    if (signal.aborted) stop()
  })
}
