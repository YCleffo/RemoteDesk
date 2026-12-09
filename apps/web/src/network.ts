import { DiagnosticHttpError, retryDelay } from './network-retry'
import { abortableDelay } from './abortable-delay'

const PROBE = 'remotedesk-network-probe-v1'
const ACK = 'remotedesk-network-probe-ack-v1'

function bounded<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise((resolve, reject) => {
    const abort = () => reject(signal.reason ?? new Error('Probe canceled'))
    signal.addEventListener('abort', abort, { once: true })
    void promise.then(resolve, reject).finally(() => signal.removeEventListener('abort', abort))
    if (signal.aborted) { signal.removeEventListener('abort', abort); abort() }
  })
}
async function gather(peer: RTCPeerConnection, description: RTCSessionDescriptionInit, signal: AbortSignal) {
  await bounded(peer.setLocalDescription(description), signal)
  if (peer.iceGatheringState === 'complete') return
  let changed: (() => void) | undefined
  try {
    await bounded(new Promise<void>(resolve => {
      changed = () => { if (peer.iceGatheringState === 'complete') resolve() }
      peer.addEventListener('icegatheringstatechange', changed)
      changed()
    }), signal)
  } finally { if (changed) peer.removeEventListener('icegatheringstatechange', changed) }
}

/** User-triggered test of browser WebRTC support, with no external ICE servers or media. */
export async function localWebRTCProbe(cancel: AbortSignal): Promise<{ rttMs: number }> {
  if (typeof RTCPeerConnection === 'undefined') throw new Error('WebRTC is not supported')
  const signal = AbortSignal.any([cancel, AbortSignal.timeout(12000)])
  signal.throwIfAborted()
  const a = new RTCPeerConnection({ iceServers: [] })
  let b: RTCPeerConnection | undefined
  let channel: RTCDataChannel | undefined
  let remote: RTCDataChannel | undefined
  try {
    b = new RTCPeerConnection({ iceServers: [] })
    b.ondatachannel = ({ channel: incoming }) => {
      if (incoming.label !== 'diagnostic') { incoming.close(); return }
      remote = incoming
      incoming.onmessage = ({ data }) => { if (data === PROBE && incoming.readyState === 'open') incoming.send(ACK) }
    }
    const dc = a.createDataChannel('diagnostic')
    channel = dc
    const opened = new Promise<void>(resolve => { dc.onopen = () => resolve() })
    const response = new Promise<unknown>(resolve => { dc.onmessage = ({ data }) => resolve(data) })
    const offer = await bounded(a.createOffer(), signal)
    await gather(a, offer, signal)
    if (!a.localDescription) throw new Error('Offer missing')
    await bounded(b.setRemoteDescription(a.localDescription), signal)
    const answer = await bounded(b.createAnswer(), signal)
    await gather(b, answer, signal)
    if (!b.localDescription) throw new Error('Answer missing')
    await bounded(a.setRemoteDescription(b.localDescription), signal)
    await bounded(opened, signal)
    const start = performance.now()
    dc.send(PROBE)
    if (await bounded(response, signal) !== ACK) throw new Error('Unexpected diagnostic response')
    return { rttMs: performance.now() - start }
  } finally {
    channel?.close()
    remote?.close()
    a.close()
    b?.close()
  }
}


type DiagnosticExchange = { offer: string; answer?: string; expiresAt: string }
type DiagnosticGrant = { id: string; expiresAt: string }
export type ProbePhase = 'preparing' | 'awaiting-approval' | 'retrying-signaling' | 'connecting' | 'recovering-peer' | 'verifying'

async function diagnosticRequest<T>(path: string, method: string, signal: AbortSignal, body?: unknown): Promise<T | undefined> {
  signal.throwIfAborted()
  const response = await fetch('/api/v1' + path, {
    method, signal, credentials: 'same-origin', cache: 'no-store',
    headers: { 'X-RemoteDesk-Request': '1', ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
    body: body === undefined ? undefined : JSON.stringify(body),
    redirect: 'error',
  })
  if (!response.ok) throw new DiagnosticHttpError(response.status, response.headers.get('Retry-After'))
  return response.status === 204 ? undefined : await response.json() as T
}

async function waitAnswer(path: string, signal: AbortSignal, onPhase: (phase: ProbePhase) => void): Promise<string> {
  let failures = 0
  let totalRetries = 0
  while (!signal.aborted) {
    try {
      const exchange = await diagnosticRequest<DiagnosticExchange>(path + '?wait=answer', 'GET', AbortSignal.any([signal, AbortSignal.timeout(6000)]))
      failures = 0
      onPhase('awaiting-approval')
      if (exchange?.answer) return exchange.answer
      // Protect against rapid empty replies from an intermediary.
      await abortableDelay(250, signal)
    } catch (error) {
      if (signal.aborted || ++totalRetries > 3) throw error
      const delay = retryDelay(error, ++failures)
      if (delay === undefined) throw error
      onPhase('retrying-signaling')
      await abortableDelay(delay, signal)
    }
  }
  throw signal.reason
}

/** One owner-initiated probe against an explicitly approved Windows peer.
 * Recovery is limited to the existing exchange and a brief ICE disconnect.
 * No automatic re-enrollment, new grant, new peer, ICE restart or replay.
 */
export async function deviceWebRTCProbe(
  deviceId: string, cancel: AbortSignal, onGrant: (id: string) => void,
  onPhase: (phase: ProbePhase) => void = () => {},
): Promise<{ rttMs: number }> {
  if (typeof RTCPeerConnection === 'undefined') throw new Error('WebRTC is not supported')
  const signal = AbortSignal.any([cancel, AbortSignal.timeout(90000)])
  signal.throwIfAborted()
  onPhase('preparing')
  const peer = new RTCPeerConnection({ iceServers: [] })
  let grant: DiagnosticGrant | undefined
  let dc: RTCDataChannel | undefined
  let disconnectTimer: ReturnType<typeof setTimeout> | undefined
  let notifyReady: (() => void) | undefined
  const clearDisconnect = () => { if (disconnectTimer !== undefined) clearTimeout(disconnectTimer); disconnectTimer = undefined }
  try {
    dc = peer.createDataChannel('diagnostic')
    let receive: ((data: unknown) => void) | undefined
    dc.onmessage = ({ data }) => receive?.(data)
    const offer = await bounded(peer.createOffer(), signal)
    await gather(peer, offer, signal)
    if (!peer.localDescription) throw new Error('Offer unavailable')
    grant = await diagnosticRequest<DiagnosticGrant>('/grants', 'POST', signal, { deviceId, scope: 'view' })
    if (!grant) throw new Error('Grant unavailable')
    const path = '/signaling/' + encodeURIComponent(grant.id)
    await diagnosticRequest(path + '/offer', 'POST', signal, { sdp: peer.localDescription.sdp })
    onGrant(grant.id)
    onPhase('awaiting-approval')
    const answer = await waitAnswer(path, signal, onPhase)
    const phase = new AbortController()
    const connectSignal = AbortSignal.any([signal, phase.signal, AbortSignal.timeout(15000)])
    const ready = () => peer.connectionState === 'connected' && dc?.readyState === 'open'
    const waitReady = async () => {
      connectSignal.throwIfAborted()
      if (ready()) return
      try {
        await bounded(new Promise<void>(resolve => {
          notifyReady = () => { if (ready()) resolve() }
          notifyReady()
        }), connectSignal)
      } finally { notifyReady = undefined }
    }
    const checkPeer = () => {
      if (connectSignal.aborted) return
      const state = peer.connectionState
      if (state === 'failed' || state === 'closed') {
        phase.abort(new Error('Peer connection failed'))
      } else if (state === 'disconnected') {
        if (disconnectTimer === undefined) {
          onPhase('recovering-peer')
          disconnectTimer = setTimeout(() => phase.abort(new Error('Peer recovery timed out')), 3000)
        }
      } else if (state === 'connected') {
        if (disconnectTimer !== undefined) onPhase('connecting')
        clearDisconnect()
        notifyReady?.()
      }
    }
    peer.onconnectionstatechange = checkPeer
    dc.onopen = () => notifyReady?.()
    dc.onclose = () => phase.abort(new Error('Diagnostic channel closed'))
    dc.onerror = () => phase.abort(new Error('Diagnostic channel failed'))
    onPhase('connecting')
    await bounded(peer.setRemoteDescription({ type: 'answer', sdp: answer }), connectSignal)
    checkPeer()
    await waitReady()
    // Re-check the current grant and exchange immediately before the single probe.
    // If the peer disconnects during verification, wait then recheck once,
    // rather than sending against stale authorization or replaying a message.
    for (let verification = 0; ; verification++) {
      onPhase('verifying')
      const exchange = await diagnosticRequest<DiagnosticExchange>(path, 'GET', connectSignal)
      if (!exchange?.answer || exchange.answer !== answer) throw new Error('Diagnostic exchange changed')
      connectSignal.throwIfAborted()
      if (ready()) break
      if (verification >= 1) throw new Error('Peer not stable')
      await waitReady()
    }
    const response = new Promise<unknown>(resolve => { receive = resolve })
    const start = performance.now()
    dc.send(PROBE)
    if (await bounded(response, connectSignal) !== ACK) throw new Error('Unexpected diagnostic response')
    return { rttMs: performance.now() - start }
  } finally {
    clearDisconnect()
    notifyReady = undefined
    peer.onconnectionstatechange = null
    if (dc) {
      dc.onopen = null; dc.onclose = null; dc.onerror = null; dc.onmessage = null
      dc.close()
    }
    peer.close()
    if (grant) {
      const id = encodeURIComponent(grant.id)
      await diagnosticRequest('/signaling/' + id, 'DELETE', AbortSignal.timeout(2000)).catch(() => undefined)
      await diagnosticRequest('/grants/' + id, 'DELETE', AbortSignal.timeout(2000)).catch(() => undefined)
    }
  }
}

