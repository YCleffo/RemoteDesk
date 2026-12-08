import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { startDesktop } from './desktop'

class FakePeer {
  static last: FakePeer
  static stats = vi.fn<() => Promise<RTCStatsReport>>()
  connectionState: RTCPeerConnectionState = 'new'
  remoteDescription: RTCSessionDescriptionInit | null = null
  onconnectionstatechange: (() => void) | null = null
  close = vi.fn()
  addTransceiver = vi.fn(() => ({ setCodecPreferences: vi.fn() }))
  createOffer = vi.fn(async () => ({ type: 'offer' as const, sdp: 'test-offer' }))
  setConfiguration = vi.fn()
  setLocalDescription = vi.fn(async () => undefined)
  setRemoteDescription = vi.fn(async (description: RTCSessionDescriptionInit) => {
    this.remoteDescription = description
    this.connectionState = 'connected'
    this.onconnectionstatechange?.()
  })
  getStats = FakePeer.stats
  constructor() { FakePeer.last = this }
}

const sessionId = '00000000-0000-4000-8000-000000000001'
const endpoint = '/api/v1/desktop/' + sessionId

function run() {
  let revoked = false
  const fetch = vi.fn(async (url: string, init: RequestInit) => {
    if (url === '/api/v1/desktop' && init.method === 'POST') return Response.json({ id: sessionId }, { status: 201 })
    if (url === endpoint + '/ice') return Response.json({ iceServers: [] })
    if (url === endpoint && init.method === 'DELETE') return new Response(null, { status: 204 })
    if (url === endpoint && init.method === 'POST') return revoked
      ? Response.json({ error: 'desktop_ended' }, { status: 404 })
      : Response.json({ id: sessionId, scope: 'view', phase: 'active', answer: 'test-answer', leaseMs: 6000 })
    throw new Error('Unexpected test request: ' + url)
  })
  vi.stubGlobal('fetch', fetch)
  const hooks = { phase: vi.fn(), video: vi.fn(), stats: vi.fn() }
  const session = startDesktop('test-device', 'view', false, hooks)
  const outcome = session.done.catch((error: unknown) => error)
  const polls = () => fetch.mock.calls.filter(([url, init]) => url === endpoint && init.method === 'POST').length
  return { ...session, outcome, hooks, polls, revoke: () => { revoked = true } }
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] })
  FakePeer.stats.mockReset()
  vi.stubGlobal('isSecureContext', true)
  vi.stubGlobal('crypto', { randomUUID: () => sessionId })
  vi.stubGlobal('RTCPeerConnection', FakePeer)
  vi.stubGlobal('RTCRtpReceiver', {
    getCapabilities: () => ({ codecs: [{ mimeType: 'video/H264', sdpFmtpLine: 'packetization-mode=1;profile-level-id=42e01f' }] }),
  })
})
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers() })

it('keeps renewing the session if reading statistics fails', async () => {
  FakePeer.stats.mockRejectedValue(new Error('Browser statistics unavailable'))
  const session = run()
  await vi.advanceTimersByTimeAsync(2000)
  expect(session.hooks.phase).toHaveBeenCalledWith('active')
  expect(session.polls()).toBeGreaterThanOrEqual(3)
  expect(FakePeer.last.close).not.toHaveBeenCalled()
  session.close()
  await session.outcome
})

it('honors revocation even while a statistics request is still pending', async () => {
  FakePeer.stats.mockReturnValue(new Promise<RTCStatsReport>(() => {}))
  const session = run()
  await vi.advanceTimersByTimeAsync(0)
  expect(session.polls()).toBe(1)
  session.revoke()
  await vi.advanceTimersByTimeAsync(800)
  expect(session.polls()).toBe(2)
  expect(await session.outcome).toMatchObject({ code: 'desktop_ended' })
  expect(FakePeer.last.close).toHaveBeenCalledOnce()
})
