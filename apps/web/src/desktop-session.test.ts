import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { startDesktop, type Scope } from './desktop'

class FakePeer {
  static last: FakePeer
  static stats = vi.fn<() => Promise<RTCStatsReport>>()
  connectionState: RTCPeerConnectionState = 'new'
  remoteDescription: RTCSessionDescriptionInit | null = null
  onconnectionstatechange: (() => void) | null = null
  close = vi.fn()
  input = {
    readyState: 'open', bufferedAmount: 0, close: vi.fn(), send: vi.fn<(data: string) => void>(),
    onopen: undefined as (() => void) | undefined,
    onmessage: undefined as ((message: { data: string }) => void) | undefined,
  }
  createDataChannel = vi.fn(() => this.input)
  addTransceiver = vi.fn(() => ({ setCodecPreferences: vi.fn() }))
  createOffer = vi.fn(async () => ({ type: 'offer' as const, sdp: 'test-offer' }))
  setConfiguration = vi.fn()
  setLocalDescription = vi.fn(async () => undefined)
  setRemoteDescription = vi.fn(async (description: RTCSessionDescriptionInit) => {
    this.remoteDescription = description
    this.connectionState = 'connected'
    this.onconnectionstatechange?.()
    this.input.onopen?.()
  })
  getStats = FakePeer.stats
  constructor() { FakePeer.last = this }
}

const sessionId = '00000000-0000-4000-8000-000000000001'
const endpoint = '/api/v1/desktop/' + sessionId

function run(scope: Scope = 'view') {
  let revoked = false
  let offline = false
  let replyScope = scope
  const fetch = vi.fn(async (url: string, init: RequestInit) => {
    if (url === '/api/v1/desktop' && init.method === 'POST') return Response.json({ id: sessionId }, { status: 201 })
    if (url === endpoint + '/ice') return Response.json({ iceServers: [] })
    if (url === endpoint && init.method === 'DELETE') return new Response(null, { status: 204 })
    if (url === endpoint && init.method === 'POST' && offline) return Response.json({ error: 'busy' }, { status: 503 })
    if (url === endpoint && init.method === 'POST') return revoked
      ? Response.json({ error: 'desktop_ended' }, { status: 404 })
      : Response.json({ id: sessionId, scope: replyScope, phase: 'active', answer: 'test-answer', leaseMs: 6000 })
    throw new Error('Unexpected test request: ' + url)
  })
  vi.stubGlobal('fetch', fetch)
  const hooks = { phase: vi.fn(), video: vi.fn(), stats: vi.fn(), keyboard: vi.fn() }
  const session = startDesktop('test-device', scope, 'auto', hooks)
  const outcome = session.done.catch((error: unknown) => error)
  const polls = () => fetch.mock.calls.filter(([url, init]) => url === endpoint && init.method === 'POST').length
  return {
    ...session, outcome, hooks, polls, revoke: () => { revoked = true },
    suspend: (value: boolean) => { offline = value },
    changeScope: (value: Scope) => { replyScope = value },
  }
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] })
  FakePeer.stats.mockReset().mockResolvedValue(new Map() as RTCStatsReport)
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

it('opens no input or file channel in view-only mode, even if send is called', async () => {
  const session = run()
  await vi.advanceTimersByTimeAsync(0)
  session.send({ t: 'key', code: 'ControlLeft', down: true })
  session.send({ t: 'button', button: 0, down: true })
  expect(FakePeer.last.createDataChannel).not.toHaveBeenCalled()
  expect(FakePeer.last.input.send).not.toHaveBeenCalled()
  session.close()
  await session.outcome
})

it('requires a keyboard capability before sending the separate NumPad', async () => {
  const session = run('control')
  await vi.advanceTimersByTimeAsync(0)
  const { input } = FakePeer.last
  expect(session.hooks.keyboard).toHaveBeenLastCalledWith(1)
  session.send({ t: 'key', code: 'NumpadEnter', down: true })
  expect(input.send).not.toHaveBeenCalled()
  input.onmessage?.({ data: '{"keyboard":2}' })
  session.send({ t: 'key', code: 'NumpadEnter', down: true })
  expect(session.hooks.keyboard).toHaveBeenLastCalledWith(2)
  expect(input.send).toHaveBeenCalledWith('{"t":"key","code":"NumpadEnter","down":true}')
  session.close()
  expect(input.send).toHaveBeenLastCalledWith('{"t":"release"}')
  await session.outcome
})

it('releases a held key and mouse button and suppresses input until a fresh poll succeeds', async () => {
  const session = run('control')
  await vi.advanceTimersByTimeAsync(0)
  const { input } = FakePeer.last
  session.send({ t: 'key', code: 'ControlLeft', down: true })
  session.send({ t: 'button', button: 0, down: true })
  session.suspend(true)
  await vi.advanceTimersByTimeAsync(800)
  expect(session.hooks.phase).toHaveBeenLastCalledWith('recovering')
  expect(input.send).toHaveBeenCalledTimes(3)
  expect(input.send).toHaveBeenLastCalledWith('{"t":"release"}')
  session.send({ t: 'text', text: 'stale' })
  session.suspend(false)
  await vi.advanceTimersByTimeAsync(350)
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  expect(input.send).toHaveBeenCalledTimes(3)
  session.send({ t: 'text', text: 'fresh' })
  expect(input.send).toHaveBeenLastCalledWith('{"t":"text","text":"fresh"}')
  session.close()
  await session.outcome
})

it('closes the peer at lease expiry and never replays input after recovery', async () => {
  const session = run('control')
  await vi.advanceTimersByTimeAsync(0)
  session.suspend(true)
  await vi.advanceTimersByTimeAsync(5999)
  expect(FakePeer.last.close).not.toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(1)
  expect(FakePeer.last.close).toHaveBeenCalledOnce()
  session.suspend(false)
  const { input } = FakePeer.last
  input.send.mockClear()
  session.send({ t: 'key', code: 'KeyC', down: true })
  await vi.advanceTimersByTimeAsync(1000)
  expect(input.send).not.toHaveBeenCalled()
  expect(input.close).toHaveBeenCalledOnce()
  await session.outcome
})

it('rejects a changed scope and closes the ordered channel', async () => {
  const session = run('control')
  await vi.advanceTimersByTimeAsync(0)
  session.changeScope('view')
  await vi.advanceTimersByTimeAsync(800)
  expect(await session.outcome).toMatchObject({ message: 'invalid_session' })
  expect(FakePeer.last.input.close).toHaveBeenCalledOnce()
  expect(FakePeer.last.close).toHaveBeenCalledOnce()
})

it('closes on input backpressure instead of leaving a held button in a live session', async () => {
  const session = run('control')
  await vi.advanceTimersByTimeAsync(0)
  const { input } = FakePeer.last
  session.send({ t: 'button', button: 0, down: true })
  input.bufferedAmount = 16385
  session.send({ t: 'button', button: 0, down: false })
  expect(input.send).toHaveBeenCalledOnce()
  expect(input.close).toHaveBeenCalledOnce()
  expect(FakePeer.last.close).toHaveBeenCalledOnce()
  await session.outcome
})
