import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { startDesktop, type Scope } from './desktop'

class FakePeer {
  static last: FakePeer
  static stats = vi.fn<() => Promise<RTCStatsReport>>()
  connectionState: RTCPeerConnectionState = 'new'
  iceConnectionState: RTCIceConnectionState = 'connected'
  remoteDescription: RTCSessionDescriptionInit | null = null
  onconnectionstatechange: (() => void) | null = null
  close = vi.fn()
  input = {
    readyState: 'open', bufferedAmount: 0, close: vi.fn(), send: vi.fn<(data: string) => void>(),
    onopen: undefined as (() => void) | undefined,
    onmessage: undefined as ((message: { data: string }) => void) | undefined,
  }
  createDataChannel = vi.fn(() => this.input)
  receiver: { transport?: { iceTransport: { getSelectedCandidatePair: () => RTCIceCandidatePair | null } } } = {}
  addTransceiver = vi.fn(() => ({ receiver: this.receiver, setCodecPreferences: vi.fn() }))
  createOffer = vi.fn(async (options?: RTCOfferOptions) => ({ type: 'offer' as const, sdp: options?.iceRestart ? 'new-offer' : 'test-offer' }))
  config: RTCConfiguration = {}
  setConfiguration = vi.fn((config: RTCConfiguration) => { this.config = config })
  getConfiguration = () => this.config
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

function run(scope: Scope = 'view', restartCapable = false, lostCreation = false, iceServers: RTCIceServer[] = [], pollAfterMs?: number, leaseMs = 6000) {
  let revoked = false
  let offline = false
  let replyScope = scope
  let recovery = false
  let generation = 0
  let loseReply = false
  const offers: string[] = []
  const creates: string[] = []
  const fetch = vi.fn(async (url: string, init: RequestInit) => {
    if (url === '/api/v1/desktop' && init.method === 'POST') {
      creates.push(String(init.body))
      if (lostCreation && creates.length === 1) throw new TypeError('reply lost')
      return Response.json({ id: sessionId }, { status: lostCreation ? 200 : 201 })
    }
    if (url === endpoint + '/ice') return Response.json({ iceServers })
    if (url === endpoint && init.method === 'DELETE') return new Response(null, { status: 204 })
    if (url === endpoint && init.method === 'POST' && offline) return Response.json({ error: 'busy' }, { status: 503 })
    if (url === endpoint && init.method === 'POST') {
      if (revoked) return Response.json({ error: 'desktop_ended' }, { status: 404 })
      const update = JSON.parse(String(init.body))
      if (update.restartSdp) {
        offers.push(update.restartSdp)
        generation = update.iceGeneration
        if (loseReply) { loseReply = false; throw new TypeError('connection lost') }
      }
      return Response.json({ id: sessionId, scope: replyScope, phase: recovery ? 'recovering' : 'active',
        restartCapable, iceGeneration: generation, answer: !generation ? 'test-answer' : recovery && !iceServers.length ? undefined : 'a=ice-ufrag:answer2', leaseMs, pollAfterMs })
    }
    throw new Error('Unexpected test request: ' + url)
  })
  vi.stubGlobal('fetch', fetch)
  const hooks = { phase: vi.fn(), video: vi.fn(), stats: vi.fn(), keyboard: vi.fn() }
  const session = startDesktop('test-device', scope, 'auto', hooks)
  const outcome = session.done.catch((error: unknown) => error)
  const polls = () => fetch.mock.calls.filter(([url, init]) => url === endpoint && init.method === 'POST').length
  return {
    ...session, outcome, hooks, polls, offers, creates, revoke: () => { revoked = true },
    loseRestartReply: () => { loseReply = true },
    recovering: (value: boolean) => { recovery = value },
    staleGeneration: () => { generation = 0 },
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

it.each([[1100, 6000, 1100], [60000, 6000, 1200], [1100, 3000, 750], [1, 6000, 750]])(
  'bounds an active poll hint of %d ms for a lease of %d ms', async (hint, lease, expected) => {
    const session = run('view', false, false, [], hint, lease)
    await vi.advanceTimersByTimeAsync(expected - 1)
    expect(session.polls()).toBe(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(session.polls()).toBe(2)
    session.close()
    await session.outcome
  },
)

it('recovers a lost create response once with identical UUID, offer and permissions', async () => {
  const session = run('control', false, true)
  await vi.advanceTimersByTimeAsync(310)
  expect(session.creates).toHaveLength(2)
  expect(session.creates[1]).toEqual(session.creates[0])
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  expect(FakePeer.last.createOffer).toHaveBeenCalledOnce()
  session.close()
  await session.outcome
})

it('restarts the same peer after a host outage and retries the same offer before reopening input', async () => {
  const session = run('control', true)
  await vi.advanceTimersByTimeAsync(0)
  const peer = FakePeer.last
  session.recovering(true)
  session.loseRestartReply()
  await vi.advanceTimersByTimeAsync(2300)
  expect(session.hooks.phase).toHaveBeenLastCalledWith('recovering')
  expect(peer.createOffer).toHaveBeenCalledTimes(2)
  expect(peer.createOffer).toHaveBeenLastCalledWith({ iceRestart: true })
  expect(session.offers).toEqual(['new-offer', 'new-offer'])
  session.send({ t: 'text', text: 'stale' })
  expect(peer.input.send).toHaveBeenCalledTimes(1)
  peer.iceConnectionState = 'checking'
  session.recovering(false)
  await vi.advanceTimersByTimeAsync(350)
  expect(peer.remoteDescription?.sdp).toBe('a=ice-ufrag:answer2')
  expect(session.hooks.phase).toHaveBeenLastCalledWith('recovering')
  expect(peer.input.send).toHaveBeenCalledTimes(1)
  peer.iceConnectionState = 'connected'
  await vi.advanceTimersByTimeAsync(350)
  expect(peer.input.send).toHaveBeenLastCalledWith('{"iceGeneration":1}')
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  session.send({ t: 'text', text: 'fresh' })
  expect(peer.input.send).toHaveBeenLastCalledWith('{"t":"text","text":"fresh"}')
  session.staleGeneration()
  await vi.advanceTimersByTimeAsync(800)
  expect(await session.outcome).toMatchObject({ message: 'invalid_session' })
  expect(peer.close).toHaveBeenCalledOnce()
})

it('keeps input suspended while connected refers to the old ICE pair', async () => {
  const session = run('control', true)
  await vi.advanceTimersByTimeAsync(0)
  const peer = FakePeer.last
  peer.createOffer.mockResolvedValue({ type: 'offer', sdp: 'a=ice-ufrag:offer2' })
  const selected = vi.fn<() => RTCIceCandidatePair | null>().mockReturnValue(null)
  peer.receiver.transport = { iceTransport: { getSelectedCandidatePair: selected } }
  session.recovering(true)
  await vi.advanceTimersByTimeAsync(2300)
  session.recovering(false)
  const pair = (local: string, remote: string) => ({
    local: { usernameFragment: local }, remote: { usernameFragment: remote },
  } as RTCIceCandidatePair)
  for (const stale of [null, pair('offer1', 'answer2'), pair('offer2', 'answer1')]) {
    selected.mockReturnValue(stale)
    await vi.advanceTimersByTimeAsync(350)
    session.send({ t: 'text', text: 'stale' })
    expect(session.hooks.phase).toHaveBeenLastCalledWith('recovering')
    expect(peer.input.send).toHaveBeenCalledTimes(1)
  }
  selected.mockReturnValue(pair('offer2', 'answer2'))
  await vi.advanceTimersByTimeAsync(350)
  expect(peer.input.send).toHaveBeenLastCalledWith('{"iceGeneration":1}')
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  session.close()
  await session.outcome
})

it('does not renegotiate a short disconnect or resume a revoked restart', async () => {
  const session = run('control', true)
  await vi.advanceTimersByTimeAsync(0)
  const peer = FakePeer.last
  peer.connectionState = 'disconnected'
  peer.onconnectionstatechange?.()
  expect(session.hooks.phase).toHaveBeenLastCalledWith('recovering')
  peer.connectionState = 'connected'
  peer.onconnectionstatechange?.()
  await vi.advanceTimersByTimeAsync(800)
  expect(session.offers).toEqual([])
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  session.recovering(true)
  peer.connectionState = 'disconnected'
  peer.onconnectionstatechange?.()
  await vi.advanceTimersByTimeAsync(1800)
  expect(session.offers).toEqual(['new-offer'])
  session.revoke()
  await vi.advanceTimersByTimeAsync(350)
  expect(await session.outcome).toMatchObject({ code: 'desktop_ended' })
  expect(peer.setRemoteDescription).toHaveBeenCalledOnce()
  expect(peer.close).toHaveBeenCalledOnce()
})

it('ends a stalled restart even if renewal replies keep arriving', async () => {
  const session = run('view', true)
  await vi.advanceTimersByTimeAsync(0)
  session.recovering(true)
  await vi.advanceTimersByTimeAsync(15000)
  expect(session.offers).toEqual(['new-offer'])
  expect(await session.outcome).toMatchObject({ message: 'peer_unreachable' })
  expect(FakePeer.last.createDataChannel).not.toHaveBeenCalled()
})

it('tries authenticated relay once when a fresh automatic ICE negotiation stalls', async () => {
  const turn = {urls: ['turn:example.test:3478'], username: 'test', credential: 'test'}
  const session = run('control', true, false, [{urls: 'stun:example.test:3478'}, turn])
  await vi.advanceTimersByTimeAsync(0)
  session.recovering(true)
  await vi.advanceTimersByTimeAsync(5800)
  expect(session.offers).toHaveLength(1)
  expect(FakePeer.last.config.iceTransportPolicy).toBe('all')
  await vi.advanceTimersByTimeAsync(1200)
  expect(FakePeer.last.config).toMatchObject({iceTransportPolicy: 'relay', iceServers: [turn]})
  expect(session.offers).toHaveLength(2)
  session.recovering(false)
  await vi.advanceTimersByTimeAsync(350)
  expect(session.hooks.phase).toHaveBeenLastCalledWith('active')
  expect(FakePeer.last.input.send).toHaveBeenLastCalledWith('{"iceGeneration":2}')
  expect(session.creates).toHaveLength(1)
  session.close()
  await session.outcome
})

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
