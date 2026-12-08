import { ApiError, request } from './identity'
import { desktopStatsSampler, type DesktopStats } from './desktop-stats'

export type Scope = 'view' | 'control'
export type Phase = 'preparing' | 'awaiting-approval' | 'connecting' | 'active' | 'recovering'
export type Input = { t: 'move'; x: number; y: number } | { t: 'button'; button: number; down: boolean }
  | { t: 'wheel'; x: number; y: number } | { t: 'key'; code: string; down: boolean }
  | { t: 'text'; text: string } | { t: 'release' }

type SignalCandidate = { candidate: string; sdpMid: string; sdpMLineIndex: number }
type Snapshot = { id: string; scope: Scope; phase: Phase; answer?: string; candidates?: SignalCandidate[]; leaseMs?: number }
type Hooks = { phase: (phase: Phase) => void; video: (stream: MediaStream) => void; stats: (stats: DesktopStats | null) => void }
const maxCandidates = 32

function pause(ms: number, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.reject(signal.reason)
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { signal.removeEventListener('abort', abort); resolve() }, ms)
    const abort = () => { clearTimeout(timer); reject(signal.reason) }
    signal.addEventListener('abort', abort, { once: true })
  })
}

export function startDesktop(deviceId: string, scope: Scope, forceRelay: boolean, hooks: Hooks) {
  const stop = new AbortController()
  const signal = stop.signal
  let peer: RTCPeerConnection | undefined
  let input: RTCDataChannel | undefined
  let leaseUntil = 0
  let requestId: string | undefined
  let leaseTimer: ReturnType<typeof setTimeout> | undefined
  let sampler: ReturnType<typeof desktopStatsSampler> | undefined

  function close() {
    if (signal.aborted) return
    clearTimeout(leaseTimer)
    if (input?.readyState === 'open' && input.bufferedAmount < 4096) {
      try { input.send('{"t":"release"}') } catch { /* peer already closed */ }
    }
    stop.abort()
    input?.close()
    peer?.close()
    sampler?.reset()
  }

  function grantUntil(until: number) {
    clearTimeout(leaseTimer)
    leaseUntil = until
    leaseTimer = setTimeout(close, Math.max(0, until - performance.now()))
  }

  const done = (async () => {
    if (!globalThis.isSecureContext || !globalThis.RTCPeerConnection || !RTCRtpReceiver.getCapabilities) {
      throw new Error('secure_browser_required')
    }
    hooks.phase('preparing')
    const pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle' })
    peer = pc
    const stats = desktopStatsSampler(() => pc.getStats(), hooks.stats)
    sampler = stats
    const tx = pc.addTransceiver('video', { direction: 'recvonly' })
    const codecs = RTCRtpReceiver.getCapabilities('video')?.codecs.filter(c => c.mimeType.toLowerCase() === 'video/h264' &&
      /(?:^|;\s*)packetization-mode=1(?:;|$)/.test(c.sdpFmtpLine ?? '') &&
      /(?:^|;\s*)profile-level-id=42e01f(?:;|$)/i.test(c.sdpFmtpLine ?? ''))
    if (!codecs?.length) throw new Error('h264_unavailable')
    tx.setCodecPreferences(codecs)
    if (scope === 'control') input = pc.createDataChannel('desktop-input-v1', { ordered: true })
    pc.ontrack = event => { if (!signal.aborted && event.track.kind === 'video') hooks.video(new MediaStream([event.track])) }
    const local: SignalCandidate[] = []
    const seen = new Set<string>()
    let gathered = 0
    pc.onicecandidate = event => {
      const c = event.candidate
      // One bundled transport; end-of-candidates is not needed to nominate a pair.
      if (!signal.aborted && c?.candidate && c.sdpMid !== null && c.sdpMLineIndex !== null && ++gathered <= maxCandidates) {
        local.push({ candidate: c.candidate, sdpMid: c.sdpMid, sdpMLineIndex: c.sdpMLineIndex })
      }
    }
    const offer = await pc.createOffer()
    signal.throwIfAborted()
    const id = crypto.randomUUID()
    requestId = id
    const endpoint = '/desktop/' + id
    const querySignal = () => AbortSignal.any([signal, AbortSignal.timeout(2300)])
    const created = performance.now()
    await request('/desktop', 'POST', { id, deviceId, scope, offer: offer.sdp }, querySignal())
    grantUntil(created + 6000)
    const ice = await request<{ iceServers: RTCIceServer[] }>(endpoint + '/ice', 'GET', undefined, querySignal())
    if (forceRelay && !ice.iceServers.some(s => [s.urls].flat().some(url => /^turns?:/.test(url)))) throw new Error('turn_not_configured')
    pc.setConfiguration({ iceServers: ice.iceServers, iceTransportPolicy: forceRelay ? 'relay' : 'all', bundlePolicy: 'max-bundle' })
    await pc.setLocalDescription(offer)
    let connected = false
    let disconnectedAt = 0
    let currentPhase: Phase = 'awaiting-approval'
    hooks.phase(currentPhase)
    function setPhase(next: Phase) {
      if (next === currentPhase) return
      if (currentPhase === 'active') stats.reset()
      currentPhase = next
      hooks.phase(next)
    }
    pc.onconnectionstatechange = () => {
      if (signal.aborted) return
      if (pc.connectionState === 'connected') { connected = true; disconnectedAt = 0 }
      else if (connected && pc.connectionState === 'disconnected' && !disconnectedAt) {
        disconnectedAt = performance.now()
        setPhase('recovering')
      }
    }
    let latestCandidates: SignalCandidate[] = []
    while (!signal.aborted) {
      if (pc.connectionState === 'failed' || (disconnectedAt && performance.now() - disconnectedAt >= 5000)) throw new Error('peer_unreachable')
      const sent = local.slice(0, 8)
      const started = performance.now()
      let reply: Snapshot
      try {
        reply = await request<Snapshot>(endpoint, 'POST', { candidates: sent }, querySignal())
      } catch (err) {
        if (signal.aborted || (err instanceof ApiError && ![429, 502, 503, 504].includes(err.status))) throw err
        if (currentPhase !== 'awaiting-approval') setPhase('recovering')
        await pause(300, signal)
        continue
      }
      if (reply.id !== id || reply.scope !== scope) throw new Error('invalid_session')
      signal.throwIfAborted()
      const ttl = reply.phase === 'awaiting-approval' ? 6000 : reply.leaseMs
      if (typeof ttl !== 'number' || ttl <= 0 || ttl > 6000 || performance.now() >= started + ttl) throw new Error('lease_expired')
      grantUntil(started + ttl)
      local.splice(0, sent.length)
      if (reply.candidates?.length) latestCandidates = reply.candidates
      if (reply.answer && !pc.remoteDescription) await pc.setRemoteDescription({ type: 'answer', sdp: reply.answer })
      if (pc.remoteDescription) {
        for (const c of latestCandidates) {
          const key = JSON.stringify(c)
          if (!seen.has(key)) { await pc.addIceCandidate({ ...c, sdpMid: c.sdpMid || null }); seen.add(key) }
        }
        latestCandidates = []
      }
      const next: Phase = disconnectedAt ? 'recovering' : reply.phase === 'active' && pc.connectionState === 'connected' ? 'active'
        : reply.phase === 'awaiting-approval' ? 'awaiting-approval' : 'connecting'
      setPhase(next)
      if (next === 'active') stats.sample()
      await pause(local.length ? 30 : next === 'active' || next === 'recovering' ? 750 : 300, signal)
    }
  })().finally(() => {
    close()
    if (requestId) void request('/desktop/' + requestId, 'DELETE', undefined, AbortSignal.timeout(2000)).catch(() => undefined)
  })

  return { done, close, send(event: Input) {
    if (signal.aborted || performance.now() >= leaseUntil || scope !== 'control' || peer?.connectionState !== 'connected' || input?.readyState !== 'open') return
    // Reliable ordered events are never silently dropped when overloaded. Close instead; the host releases held input.
    if (input.bufferedAmount > 16_384) { close(); return }
    try { input.send(JSON.stringify(event)) } catch { close() }
  } }
}
