import { afterEach, describe, expect, it, vi } from 'vitest'
import { deviceWebRTCProbe } from './network'

class FakeChannel {
  readyState = 'connecting'
  onopen: (() => void) | null = null
  onmessage: ((event: { data: string }) => void) | null = null
  onclose: (() => void) | null = null
  onerror: (() => void) | null = null
  close = vi.fn(() => { this.readyState = 'closed' })
  send = vi.fn(() => this.onmessage?.({ data: 'remotedesk-network-probe-ack-v1' }))
}
class FakePeer {
  static last: FakePeer
  channel = new FakeChannel()
  localDescription: { type: 'offer'; sdp: string } | null = null
  iceGatheringState = 'complete'
  connectionState = 'new'
  onconnectionstatechange: (() => void) | null = null
  close = vi.fn()
  constructor() { FakePeer.last = this }
  createDataChannel = vi.fn(() => this.channel)
  createOffer = vi.fn(async () => ({ type: 'offer' as const, sdp: 'test-offer' }))
  setLocalDescription = vi.fn(async (desc: { type: 'offer'; sdp: string }) => { this.localDescription = desc })
  setRemoteDescription = vi.fn(async () => { this.channel.readyState = 'open'; this.change('connected'); this.channel.onopen?.() })
  change(state: string) { this.connectionState = state; this.onconnectionstatechange?.() }
}
function reply(status: number, body?: unknown, retryAfter?: string) {
  return new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...(retryAfter === undefined ? {} : { 'Retry-After': retryAfter }) } })
}
const id = 'synthetic-grant'
function installFetch(options: {
  deny?: boolean; retry?: boolean; overload?: boolean; exhausted?: boolean;
  recovery?: boolean; failed?: boolean; changed?: boolean; cancel?: AbortController;
  mutationFailure?: boolean;
} = {}) {
  let polls = 0
  let verifications = 0
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    const method = init?.method
    if (path === '/api/v1/grants' && method === 'POST') return reply(201, { id, expiresAt: 'test' })
    if (path.endsWith('/offer')) {
      if (options.mutationFailure) throw new TypeError('uncertain mutation response')
      return reply(201, { expiresAt: 'test' })
    }
    if (path.endsWith('?wait=answer')) {
      polls++
      if (options.deny) return reply(404, { error: 'not_found' })
      if (options.exhausted || (options.retry && polls === 1)) throw new TypeError('temporary network failure')
      if (options.overload && polls === 1) return reply(503, {}, '0')
      if (options.cancel) { options.cancel.abort(); throw new TypeError('canceled') }
      if (!options.recovery && !options.failed && !options.changed && polls === (options.retry || options.overload ? 2 : 1)) return reply(204)
      return reply(200, { answer: 'test-answer' })
    }
    if (method === 'DELETE') return reply(204)
    verifications++
    if (options.failed) FakePeer.last.change('failed')
    if (options.recovery && verifications === 1) {
      FakePeer.last.change('disconnected')
      setTimeout(() => FakePeer.last.change('connected'), 10)
    }
    return reply(200, { offer: 'test-offer', answer: options.changed ? 'different-answer' : 'test-answer' })
  })
  vi.stubGlobal('RTCPeerConnection', FakePeer)
  vi.stubGlobal('fetch', fetcher)
  return fetcher
}
afterEach(() => vi.unstubAllGlobals())

describe('device diagnostic lifecycle', () => {
  it('retries transient signaling, sends the fixed probe and cleans up', async () => {
    const fetcher = installFetch({ retry: true })
    const grant = vi.fn()
    const phase = vi.fn()
    const result = await deviceWebRTCProbe('test-device', new AbortController().signal, grant, phase)
    expect(result.rttMs).toBeGreaterThanOrEqual(0)
    expect(grant).toHaveBeenCalledWith(id)
    expect(phase).toHaveBeenCalledWith('retrying-signaling')
    expect(FakePeer.last.channel.send).toHaveBeenCalledExactlyOnceWith('remotedesk-network-probe-v1')
    expect(FakePeer.last.channel.close).toHaveBeenCalledOnce()
    expect(FakePeer.last.close).toHaveBeenCalledOnce()
    const deletes = fetcher.mock.calls.filter(([,init]) => init?.method === 'DELETE').map(([path]) => path)
    expect(deletes).toEqual(['/api/v1/signaling/' + id, '/api/v1/grants/' + id])
  })
  it('recovers from temporary server overload without replaying mutations', async () => {
    const fetcher = installFetch({ overload: true })
    await deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn())
    expect(fetcher.mock.calls.filter(([,init]) => init?.method === 'POST')).toHaveLength(2)
    expect(FakePeer.last.channel.send).toHaveBeenCalledOnce()
  })
  it('fails closed without retrying an authorization error', async () => {
    const fetcher = installFetch({ deny: true })
    await expect(deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn())).rejects.toThrow('HTTP 404')
    expect(fetcher.mock.calls.filter(([path]) => path.endsWith('?wait=answer'))).toHaveLength(1)
    expect(FakePeer.last.channel.send).not.toHaveBeenCalled()
    expect(FakePeer.last.close).toHaveBeenCalledOnce()
  })
  it('limits transient retries to three', async () => {
    const fetcher = installFetch({ exhausted: true })
    await expect(deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn())).rejects.toThrow('temporary network failure')
    expect(fetcher.mock.calls.filter(([path]) => path.endsWith('?wait=answer'))).toHaveLength(4)
    expect(FakePeer.last.channel.send).not.toHaveBeenCalled()
  })
  it('rechecks authorization after a short peer disconnect and sends only once', async () => {
    const fetcher = installFetch({ recovery: true })
    const phase = vi.fn()
    await deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn(), phase)
    expect(phase).toHaveBeenCalledWith('recovering-peer')
    expect(fetcher.mock.calls.filter(([path,init]) => path.endsWith(id) && init?.method === 'GET')).toHaveLength(2)
    expect(FakePeer.last.channel.send).toHaveBeenCalledOnce()
  })
  it('stops on terminal peer failure or changed exchange', async () => {
    for (const options of [{ failed: true }, { changed: true }]) {
      installFetch(options)
      await expect(deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn())).rejects.toBeDefined()
      expect(FakePeer.last.channel.send).not.toHaveBeenCalled()
      expect(FakePeer.last.close).toHaveBeenCalledOnce()
    }
  })
  it('never retries an uncertain offer mutation', async () => {
    const fetcher = installFetch({ mutationFailure: true })
    await expect(deviceWebRTCProbe('test-device', new AbortController().signal, vi.fn())).rejects.toThrow('uncertain mutation response')
    expect(fetcher.mock.calls.filter(([path]) => path.endsWith('/offer'))).toHaveLength(1)
    expect(FakePeer.last.channel.send).not.toHaveBeenCalled()
  })
  it('cleans up after cancellation while polling', async () => {
    const controller = new AbortController()
    const fetcher = installFetch({ cancel: controller })
    await expect(deviceWebRTCProbe('test-device', controller.signal, vi.fn())).rejects.toBeDefined()
    expect(FakePeer.last.close).toHaveBeenCalledOnce()
    expect(fetcher.mock.calls.filter(([,init]) => init?.method === 'DELETE')).toHaveLength(2)
  })
  it('does not open a peer when already canceled', async () => {
    const fetcher = installFetch()
    const controller = new AbortController()
    controller.abort()
    await expect(deviceWebRTCProbe('test-device', controller.signal, vi.fn())).rejects.toBeDefined()
    expect(fetcher).not.toHaveBeenCalled()
  })
})
