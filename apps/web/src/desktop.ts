import { supportedKey, type KeyCode, type KeyboardVersion } from './desktop-input'
import { DataLink, rights, sameRights, validRights, type DataRights } from './desktop-data'
import { ApiError, request } from './identity'
import { desktopStatsSampler, type DesktopStats } from './desktop-stats'
import { opusCodecs, videoPolicy, type MediaOptions, type VideoQuality } from './desktop-media'
import { defaults, iceConfiguration, videoOptions, type Route, type VideoPreferences } from './connection-settings'
import { abortableDelay } from './abortable-delay'

export type Scope = 'view' | 'control'
export type Phase = 'preparing' | 'awaiting-approval' | 'connecting' | 'active' | 'recovering'
export type Input = { t: 'move'; x: number; y: number } | { t: 'button'; button: number; down: boolean }
  | { t: 'wheel'; x: number; y: number } | { t: 'key'; code: KeyCode; down: boolean }
  | { t: 'text'; text: string } | { t: 'release' }

type SignalCandidate = { candidate: string; sdpMid: string; sdpMLineIndex: number }
type Snapshot = { id: string; scope: Scope; directOnly?: boolean; data?: DataRights; audio?: boolean; monitors?: number; monitor?: number; encoder?: DesktopStats['encoder']; audioUnavailable?: boolean; phase: Phase; answer?: string; candidates?: SignalCandidate[]; leaseMs?: number }
type Hooks = {
  data?: (link: DataLink) => void
  audio?: (stream: MediaStream) => void
  unavailable?: () => void
  bufferRejected?: (rejected: boolean) => void
  quality?: (video: VideoQuality) => void
  published?: (index: number) => void
  keyboard?: (version: KeyboardVersion | null) => void
  phase: (phase: Phase) => void
  video: (stream: MediaStream) => void
  stats: (stats: DesktopStats | null) => void
}
const maxCandidates = 32

export function startDesktop(deviceId: string, scope: Scope, route: Route, hooks: Hooks, requested: DataRights = {}, media: MediaOptions = { supported: false, audio: false }) {
  const { supported, audio, monitors = 0 } = media
  let monitor = 0
  let switchingAt: number | undefined
  let published = false
  let encoder: DesktopStats['encoder']
  const directOnly = route === 'direct'
  let prefs: VideoPreferences = { ...(media.video ?? defaults) }
  let receiver: RTCRtpReceiver | undefined
  function applyBuffer() {
    if (!receiver || !('jitterBufferTarget' in receiver)) return
    try {
      receiver.jitterBufferTarget = prefs.buffer === 'auto' ? null : Number(prefs.buffer)
      hooks.bufferRejected?.(false)
    } catch {
      try { receiver.jitterBufferTarget = null } catch { /* browser keeps its previous target */ }
      hooks.bufferRejected?.(true)
    }
  }
  let muted = false
  const policy = videoPolicy()
  const quality = () => prefs.profile === 'auto' ? policy.current() : prefs.profile
  const stop = new AbortController()
  const signal = stop.signal
  let peer: RTCPeerConnection | undefined
  let input: RTCDataChannel | undefined
  let keyboard: KeyboardVersion = 1
  let active = false
  let link: DataLink | undefined
  const data = Object.freeze({ ...requested })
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
    link?.close()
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
    if (!validRights(scope, data) || (audio && !supported) ||
      (monitors !== 0 && (!supported || !Number.isInteger(monitors) || monitors < 2 || monitors > 8))) throw new Error('invalid_session')
    if (!globalThis.isSecureContext || !globalThis.RTCPeerConnection || !globalThis.RTCRtpReceiver?.getCapabilities) {
      throw new Error('secure_browser_required')
    }
    hooks.phase('preparing')
    const pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle' })
    peer = pc
    const stats = desktopStatsSampler(() => pc.getStats(), sample => {
      if (supported) {
        policy.observe(sample, performance.now())
        hooks.quality?.(quality())
      }
      hooks.stats(sample && encoder ? { ...sample, encoder } : sample)
    })
    sampler = stats
    const tx = pc.addTransceiver('video', { direction: 'recvonly' })
    receiver = tx.receiver
    applyBuffer()
    const codecs = RTCRtpReceiver.getCapabilities('video')?.codecs.filter(c => c.mimeType.toLowerCase() === 'video/h264' &&
      /(?:^|;\s*)packetization-mode=1(?:;|$)/.test(c.sdpFmtpLine ?? '') &&
      /(?:^|;\s*)profile-level-id=42e01f(?:;|$)/i.test(c.sdpFmtpLine ?? ''))
    if (!codecs?.length || typeof tx.setCodecPreferences !== 'function') throw new Error('h264_unavailable')
    tx.setCodecPreferences(codecs)
    if (audio) {
      const opus = opusCodecs()
      if (!opus.length) throw new Error('opus_unavailable')
      pc.addTransceiver('audio', { direction: 'recvonly' }).setCodecPreferences(opus)
    }
    if (scope === 'control') {
      input = pc.createDataChannel('desktop-input-v1', { ordered: true })
      input.onopen = () => { if (!signal.aborted) hooks.keyboard?.(keyboard) }
      input.onmessage = ({ data }) => {
        if (!signal.aborted && data === '{"keyboard":2}') { keyboard = 2; hooks.keyboard?.(keyboard) }
      }
      input.onclose = () => { if (!signal.aborted) { hooks.keyboard?.(null); close() } }
      if (rights.some(key => data[key])) {
        const channel = pc.createDataChannel('desktop-data-v1', { ordered: true })
        link = new DataLink(channel, data, () => !signal.aborted && active && performance.now() < leaseUntil && pc.connectionState === 'connected', close)
        channel.onopen = () => { if (!signal.aborted && link) hooks.data?.(link) }
      }
    }
    pc.ontrack = event => {
      if (signal.aborted) return
      if (event.track.kind === 'video') hooks.video(new MediaStream([event.track]))
      else if (audio && event.track.kind === 'audio') hooks.audio?.(new MediaStream([event.track]))
      else close()
    }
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
    const grant = await request<{ id: string; directOnly?: boolean; data?: DataRights; audio?: boolean; monitors?: number }>('/desktop', 'POST', { id, deviceId, scope, offer: offer.sdp, directOnly: directOnly || undefined, monitors: monitors || undefined, audio: audio || undefined, data: link ? data : undefined }, querySignal())
    if (grant.id !== id || (grant.directOnly ?? false) !== directOnly || (grant.monitors ?? 0) !== monitors || (grant.audio ?? false) !== audio || !sameRights(data, grant.data)) throw new Error('invalid_session')
    grantUntil(created + 6000)
    const ice = await request<{ iceServers: RTCIceServer[] }>(endpoint + '/ice', 'GET', undefined, querySignal())
    pc.setConfiguration(iceConfiguration(ice.iceServers, route))
    await pc.setLocalDescription(offer)
    let connected = false
    let disconnectedAt = 0
    let currentPhase: Phase = 'awaiting-approval'
    hooks.phase(currentPhase)
    function setPhase(next: Phase) {
      if (next === currentPhase) return
      active = next === 'active'
      link?.setActive(active)
      if (currentPhase === 'active') {
        stats.reset()
        if (input?.readyState === 'open') {
          try { input.send('{"t":"release"}') } catch { close() }
        }
      }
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
      if (switchingAt !== undefined && performance.now() - switchingAt >= 10_000) throw new Error('monitor_timeout')
      if (pc.connectionState === 'failed' || (disconnectedAt && performance.now() - disconnectedAt >= 5000)) throw new Error('peer_unreachable')
      const sent = local.slice(0, 8)
      const started = performance.now()
      let reply: Snapshot
      try {
        reply = await request<Snapshot>(endpoint, 'POST', {
          candidates: sent, monitor: monitor || undefined, audioMuted: audio && muted || undefined,
          ...(supported ? videoOptions(prefs, quality()) : {}),
        }, querySignal())
      } catch (err) {
        if (signal.aborted || (err instanceof ApiError && ![429, 502, 503, 504].includes(err.status))) throw err
        if (currentPhase !== 'awaiting-approval') setPhase('recovering')
        await abortableDelay(300, signal)
        continue
      }
      if (reply.id !== id || reply.scope !== scope || (reply.directOnly ?? false) !== directOnly || (reply.monitors ?? 0) !== monitors || (reply.audio ?? false) !== audio || !sameRights(data, reply.data)) throw new Error('invalid_session')
      signal.throwIfAborted()
      const ttl = reply.phase === 'awaiting-approval' ? 6000 : reply.leaseMs
      if (typeof ttl !== 'number' || ttl <= 0 || ttl > 6000 || performance.now() >= started + ttl) throw new Error('lease_expired')
      grantUntil(started + ttl)
      encoder = reply.encoder === 'hardware' || reply.encoder === 'software' ? reply.encoder : undefined
      if (audio && reply.audioUnavailable) hooks.unavailable?.()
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
      if (next === 'active') {
        stats.sample()
        if (switchingAt !== undefined && !published && (reply.monitor ?? 0) === monitor) {
          published = true
          hooks.published?.(monitor)
        }
      }
      await abortableDelay(local.length ? 30 : next === 'active' || next === 'recovering' ? 750 : 300, signal)
    }
  })().finally(() => {
    close()
    if (requestId) void request('/desktop/' + requestId, 'DELETE', undefined, AbortSignal.timeout(2000)).catch(() => undefined)
  })

  return { done, close,
    switchMonitor(index: number) {
      if (!active || signal.aborted || switchingAt !== undefined || !Number.isInteger(index) || index < 0 || index >= monitors || index === monitor) return false
      monitor = index
      switchingAt = performance.now()
      published = false
      return true
    },
    presentMonitor(index: number) {
      if (!active || signal.aborted || switchingAt === undefined || index !== monitor || !published || performance.now() >= leaseUntil) return false
      if (scope === 'control') {
        if (input?.readyState !== 'open') return false
        if (input.bufferedAmount > 16_384) { close(); return false }
        try { input.send(JSON.stringify({ monitor: index })) } catch { close(); return false }
      }
      switchingAt = undefined
      return true
    },
    setMuted(value: boolean) { if (audio) muted = value },
    setVideo(value: VideoPreferences) {
      if (signal.aborted) return
      const changed = value.buffer !== prefs.buffer
      prefs = { ...value }
      if (changed) applyBuffer()
      if (supported) hooks.quality?.(quality())
    },
    send(event: Input) {
    if (signal.aborted || performance.now() >= leaseUntil || scope !== 'control' || peer?.connectionState !== 'connected' || input?.readyState !== 'open') return
    if (((!active || switchingAt !== undefined) && event.t !== 'release') || (event.t === 'key' && !supportedKey(event.code, keyboard))) return
    // Reliable ordered events are never silently dropped when overloaded. Close instead; the host releases held input.
    if (input.bufferedAmount > 16_384) { close(); return }
    try { input.send(JSON.stringify(event)) } catch { close() }
  } }
}
