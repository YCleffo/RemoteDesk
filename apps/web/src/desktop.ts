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
type Snapshot = {
  id: string; scope: Scope; directOnly?: boolean; data?: DataRights; audio?: boolean; monitors?: number
  monitor?: number; encoder?: DesktopStats['encoder']; audioUnavailable?: boolean
  phase: Phase; answer?: string; candidates?: SignalCandidate[]; leaseMs?: number
  relayPressure?: number; pollAfterMs?: number
  restartCapable?: boolean; iceGeneration?: number
}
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
const iceFragment = (sdp?: string) => /^a=ice-ufrag:(\S+)/m.exec(sdp ?? '')?.[1]

function transient(error: unknown) {
  return error instanceof ApiError ? [429, 502, 503, 504].includes(error.status) :
    error instanceof TypeError || (error instanceof DOMException && error.name === 'TimeoutError')
}

export function startDesktop(deviceId: string, scope: Scope, route: Route, hooks: Hooks, requested: DataRights = {}, media: MediaOptions = { supported: false, audio: false }) {
  const { supported, audio, monitors = 0 } = media
  let monitor = 0
  let switchingAt: number | undefined
  let published = false
  let encoder: DesktopStats['encoder']
  const directOnly = route === 'direct'
  let prefs: VideoPreferences = { ...(media.video ?? defaults) }
  let receiver: RTCRtpReceiver | undefined
  let appliedBufferMs = 0
  function applyBuffer() {
    if (!receiver || !('jitterBufferTarget' in receiver)) return
    try {
      receiver.jitterBufferTarget = prefs.buffer === 'auto' ? null : Number(prefs.buffer)
      appliedBufferMs = receiver.jitterBufferTarget ?? 0
      hooks.bufferRejected?.(false)
    } catch {
      try { receiver.jitterBufferTarget = null } catch { /* browser keeps its previous target */ }
      appliedBufferMs = 0
      hooks.bufferRejected?.(true)
    }
  }
  let muted = false
  let policy = videoPolicy()
  let relayPressure = 0
  const quality = () => prefs.profile === 'auto' ? policy.current() : prefs.profile
  const stop = new AbortController()
  const signal = stop.signal
  let peer: RTCPeerConnection | undefined
  let input: RTCDataChannel | undefined
  let dataChannel: RTCDataChannel | undefined
  let keyboard: KeyboardVersion = 1
  let active = false
  let generation = 0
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
        if (prefs.profile === 'auto') policy.observe(sample, performance.now(), relayPressure, appliedBufferMs)
        hooks.quality?.(quality())
      }
      hooks.stats(sample ? { ...sample, encoder, iceRestarts: generation } : null)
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
        dataChannel = channel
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
    let fragment: string | undefined
    pc.onicecandidate = event => {
      const c = event.candidate
      if (fragment && c?.usernameFragment && c.usernameFragment !== fragment) return
      // One bundled transport; end-of-candidates is not needed to nominate a pair.
      if (!signal.aborted && c?.candidate && c.sdpMid !== null && c.sdpMLineIndex !== null && ++gathered <= maxCandidates) {
        local.push({ candidate: c.candidate, sdpMid: c.sdpMid, sdpMLineIndex: c.sdpMLineIndex })
      }
    }
    const offer = await pc.createOffer()
    signal.throwIfAborted()
    fragment = iceFragment(offer.sdp)
    const id = crypto.randomUUID()
    requestId = id
    const endpoint = '/desktop/' + id
    const querySignal = () => AbortSignal.any([signal, AbortSignal.timeout(2300)])
    const created = performance.now()
    // Only the exact same creation body can recover an unanswered POST.
    // Keep the original deadline even if the server returns a replay.
    const create = () => request<Pick<Snapshot, 'id' | 'directOnly' | 'data' | 'audio' | 'monitors'>>('/desktop', 'POST', {
      id, deviceId, scope, offer: offer.sdp, directOnly: directOnly || undefined, monitors: monitors || undefined,
      audio: audio || undefined, data: link ? data : undefined,
    }, querySignal())
    const grant = await create().catch(async error => {
      if (!transient(error) || error instanceof ApiError && [429, 503].includes(error.status)) throw error
      await abortableDelay(300, signal)
      if (performance.now() >= created + 6000) throw new Error('lease_expired')
      return create()
    })
    signal.throwIfAborted()
    if (grant.id !== id || (grant.directOnly ?? false) !== directOnly || (grant.monitors ?? 0) !== monitors || (grant.audio ?? false) !== audio || !sameRights(data, grant.data)) throw new Error('invalid_session')
    grantUntil(created + 6000)
    const ice = await request<{ iceServers: RTCIceServer[] }>(endpoint + '/ice', 'GET', undefined, querySignal())
    const config = iceConfiguration(ice.iceServers, route)
    pc.setConfiguration(config)
    const relayAvailable = route === 'auto' && config.iceServers?.some(server => [server.urls].flat().some(url => /^turns?:/.test(url)))
    await pc.setLocalDescription(offer)
    signal.throwIfAborted()
    let established = false
    let disconnectedAt: number | undefined
    let restartCapable = false
    let answered = -1
    let restartOffer: string | undefined
    let restartUntil: number | undefined
    let tryRelayAt: number | undefined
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
    function disconnected() {
      disconnectedAt ??= performance.now()
      setPhase('recovering')
    }
    pc.onconnectionstatechange = () => {
      if (signal.aborted || !established) return
      if (pc.connectionState !== 'connected') disconnected()
    }
    let latestCandidates: SignalCandidate[] = []
    function restartPairReady() {
      // "connected" can still refer to the previous generation. Use the
      // bundled video transport without blocking lease renewals on getStats().
      const ice = tx.receiver.transport?.iceTransport
      if (!ice?.getSelectedCandidatePair) return true
      const pair = ice.getSelectedCandidatePair()
      if (!pair) return false
      // Some browsers omit one or both fragments from selected candidates.
      return (!pair.local.usernameFragment || pair.local.usernameFragment === fragment) &&
        (!pair.remote.usernameFragment || pair.remote.usernameFragment === iceFragment(pc.remoteDescription?.sdp))
    }
    async function restartIce() {
      const nextOffer = await pc.createOffer({ iceRestart: true })
      signal.throwIfAborted()
      if (!nextOffer.sdp) throw new Error('peer_unreachable')
      restartOffer = nextOffer.sdp
      generation++
      fragment = iceFragment(restartOffer)
      local.length = gathered = 0
      seen.clear()
      latestCandidates = []
      await pc.setLocalDescription(nextOffer)
      signal.throwIfAborted()
    }
    while (!signal.aborted) {
      const now = performance.now()
      if (now >= leaseUntil) throw new Error('lease_expired')
      if (switchingAt !== undefined && performance.now() - switchingAt >= 10_000) throw new Error('monitor_timeout')
      const failed = pc.connectionState === 'failed'
      if (restartUntil !== undefined) {
        if (now >= restartUntil) throw new Error('peer_unreachable')
        if (tryRelayAt !== undefined && now >= tryRelayAt && generation < 3 && answered === generation) {
          tryRelayAt = undefined
          pc.setConfiguration(iceConfiguration(ice.iceServers, 'relay'))
          await restartIce()
        }
      } else if (failed || (disconnectedAt !== undefined && now - disconnectedAt >= 1200)) {
        if (established && restartCapable && generation < 3) {
          disconnected()
          restartUntil = now + 12_000
          if (relayAvailable) pc.setConfiguration(config)
          await restartIce()
        } else if (failed || (disconnectedAt !== undefined && now - disconnectedAt >= 5000)) {
          throw new Error('peer_unreachable')
        }
      }
      const sent = restartOffer ? [] : local.slice(0, 8)
      const started = performance.now()
      let reply: Snapshot
      try {
        reply = await request<Snapshot>(endpoint, 'POST', {
          iceGeneration: generation || undefined, restartSdp: restartOffer,
          candidates: sent, monitor: monitor || undefined, audioMuted: audio && muted || undefined,
          ...(supported ? videoOptions(prefs, quality()) : {}),
        }, querySignal())
      } catch (err) {
        if (signal.aborted || !transient(err)) throw err
        if (currentPhase !== 'awaiting-approval') setPhase('recovering')
        await abortableDelay(300, signal)
        continue
      }
      if (reply.id !== id || reply.scope !== scope || (reply.directOnly ?? false) !== directOnly || (reply.monitors ?? 0) !== monitors || (reply.audio ?? false) !== audio || !sameRights(data, reply.data)) throw new Error('invalid_session')
      signal.throwIfAborted()
      if ((reply.iceGeneration ?? 0) !== generation || (generation && !reply.restartCapable) ||
          (established && reply.phase === 'awaiting-approval')) throw new Error('invalid_session')
      relayPressure = reply.relayPressure === 1 || reply.relayPressure === 2 ? reply.relayPressure : 0
      restartCapable = reply.restartCapable === true
      if (restartOffer && relayAvailable && pc.getConfiguration().iceTransportPolicy !== 'relay') {
        tryRelayAt = performance.now() + 4500
      }
      restartOffer = undefined
      const ttl = reply.phase === 'awaiting-approval' ? 6000 : reply.leaseMs
      if (typeof ttl !== 'number' || !Number.isInteger(ttl) || ttl <= 0 || ttl > 6000 ||
          performance.now() >= Math.min(leaseUntil, started + ttl)) throw new Error('lease_expired')
      grantUntil(started + ttl)
      encoder = reply.encoder === 'hardware' || reply.encoder === 'software' ? reply.encoder : undefined
      if (audio && reply.audioUnavailable) hooks.unavailable?.()
      local.splice(0, sent.length)
      if (reply.candidates?.length) latestCandidates = reply.candidates
      if (reply.answer && answered !== generation) {
        await pc.setRemoteDescription({ type: 'answer', sdp: reply.answer })
        answered = generation
      }
      if (answered === generation) {
        for (const c of latestCandidates) {
          const key = JSON.stringify(c)
          if (!seen.has(key)) {
            await pc.addIceCandidate({ ...c, sdpMid: c.sdpMid || null, usernameFragment: iceFragment(pc.remoteDescription?.sdp) })
            seen.add(key)
          }
        }
        latestCandidates = []
      }
      signal.throwIfAborted()
      const iceReady = !generation || ['connected', 'completed'].includes(pc.iceConnectionState)
      const ready = reply.phase === 'active' && answered === generation && pc.connectionState === 'connected' && iceReady &&
        (restartUntil === undefined || restartPairReady())
      if (ready) {
        if (restartUntil !== undefined) {
          if (performance.now() >= restartUntil) throw new Error('peer_unreachable')
          for (const channel of [input, dataChannel]) {
            if (!channel) continue
            if (channel.readyState !== 'open') throw new Error('peer_unreachable')
            channel.send(JSON.stringify({ iceGeneration: generation }))
          }
          restartUntil = undefined
          tryRelayAt = undefined
        }
        established = true
        disconnectedAt = undefined
      } else if (established) disconnected()
      const next: Phase = ready ? 'active' : established ? 'recovering'
        : reply.phase === 'awaiting-approval' ? 'awaiting-approval' : 'connecting'
      setPhase(next)
      if (next === 'active') {
        stats.sample()
        if (switchingAt !== undefined && !published && (reply.monitor ?? 0) === monitor) {
          published = true
          hooks.published?.(monitor)
        }
      }
      const steady = Number.isInteger(reply.pollAfterMs) && ttl >= 4000 && switchingAt === undefined
        ? Math.max(750, Math.min(1200, reply.pollAfterMs!)) : 750
      await abortableDelay(local.length ? 30 : next === 'active' ? steady : 300, signal)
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
      if (prefs.profile !== 'auto' && value.profile === 'auto') policy = videoPolicy()
      prefs = { ...value }
      if (changed) applyBuffer()
      if (supported) hooks.quality?.(quality())
    },
    send(event: Input) {
      if (signal.aborted || performance.now() >= leaseUntil || scope !== 'control' || peer?.connectionState !== 'connected' || input?.readyState !== 'open') return
      if (((!active || switchingAt !== undefined) && event.t !== 'release') || (event.t === 'key' && !supportedKey(event.code, keyboard))) return
      // Close on overload so the host releases held input.
      if (input.bufferedAmount > 16_384) { close(); return }
      try { input.send(JSON.stringify(event)) } catch { close() }
    },
  }
}
