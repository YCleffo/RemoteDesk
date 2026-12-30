type Path = 'direct' | 'relay' | 'unknown'

export type DesktopStats = {
  path: Path
  iceRestarts?: number
  browserRelayProtocol?: 'udp' | 'tcp' | 'tls'
  rttMs?: number
  resolution?: { width: number; height: number }
  codec?: string
  encoder?: 'hardware' | 'software'
  fps?: number
  bitrateBps?: number
  packetLossPercent?: number
  videoBufferMs?: number
  videoDecodeMs?: number
}

type Stat = Record<string, unknown>
type VideoSample = {
  streamId: string
  pairId?: string
  timestamp: number
  frames?: number
  bytes?: number
  received?: number
  lost?: number
  bufferSeconds?: number
  emitted?: number
  decodeSeconds?: number
}

const sampleIntervalMs = 1000
const staleAfterMs = 3500

function number(value: unknown, minimum = 0): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) && value >= minimum ? value : undefined
}

function delta(now: number | undefined, before: number | undefined) {
  return now === undefined || before === undefined ? undefined : number(now - before)
}

function directCandidate(type: unknown) { return type === 'host' || type === 'srflx' || type === 'prflx' }

function read(report: RTCStatsReport, before: VideoSample | undefined) {
  const get = (id: unknown, type: string): Stat | undefined => {
    const value = typeof id === 'string' ? report.get(id) as Stat | undefined : undefined
    return value?.type === type ? value : undefined
  }
  let video: Stat | undefined
  let fallbackTransport: Stat | undefined
  let ambiguousTransport = false
  for (const stat of report.values() as Iterable<Stat>) {
    if (stat.type === 'inbound-rtp' && (stat.kind ?? stat.mediaType) === 'video' &&
      (!video || (number(video.framesDecoded) === undefined && number(stat.framesDecoded) !== undefined))) video = stat
    if (stat.type === 'transport' && typeof stat.selectedCandidatePairId === 'string') {
      if (fallbackTransport) ambiguousTransport = true
      else fallbackTransport = stat
    }
  }
  const transport = typeof video?.transportId === 'string'
    ? get(video.transportId, 'transport')
    : ambiguousTransport ? undefined : fallbackTransport
  const pair = get(transport?.selectedCandidatePairId, 'candidate-pair')
  const local = get(pair?.localCandidateId, 'local-candidate')
  const remote = get(pair?.remoteCandidateId, 'remote-candidate')
  const stats: DesktopStats = { path: local?.candidateType === 'relay' || remote?.candidateType === 'relay'
    ? 'relay' : directCandidate(local?.candidateType) && directCandidate(remote?.candidateType) ? 'direct' : 'unknown' }
  if (local?.candidateType === 'relay' && (local.relayProtocol === 'udp' || local.relayProtocol === 'tcp' || local.relayProtocol === 'tls')) {
    stats.browserRelayProtocol = local.relayProtocol
  }
  const rtt = number(pair?.currentRoundTripTime)
  if (rtt !== undefined) stats.rttMs = number(rtt * 1000)

  const width = number(video?.frameWidth, 1), height = number(video?.frameHeight, 1)
  if (width !== undefined && height !== undefined) stats.resolution = { width, height }
  const mimeType = get(video?.codecId, 'codec')?.mimeType
  if (typeof mimeType === 'string' && /^video\/[A-Za-z0-9-]{1,16}$/i.test(mimeType)) {
    stats.codec = mimeType.slice('video/'.length).toUpperCase()
  }
  const timestamp = number(video?.timestamp)
  if (typeof video?.id !== 'string' || timestamp === undefined) return { stats, video: undefined }
  const sample: VideoSample = { streamId: video.id, pairId: typeof pair?.id === 'string' ? pair.id : undefined, timestamp,
    frames: number(video.framesDecoded), bytes: number(video.bytesReceived),
    received: number(video.packetsReceived), lost: number(video.packetsLost, -Infinity),
    bufferSeconds: number(video.jitterBufferDelay), emitted: number(video.jitterBufferEmittedCount),
    decodeSeconds: number(video.totalDecodeTime) }
  if (before?.streamId === sample.streamId && before.pairId === sample.pairId) {
    const elapsed = timestamp - before.timestamp
    if (elapsed > 0 && elapsed <= staleAfterMs) {
      const frames = delta(sample.frames, before.frames), bytes = delta(sample.bytes, before.bytes)
      if (frames !== undefined) stats.fps = number(frames * 1000 / elapsed)
      if (bytes !== undefined) stats.bitrateBps = number(bytes * 8000 / elapsed)
      const bufferSeconds = delta(sample.bufferSeconds, before.bufferSeconds), emitted = delta(sample.emitted, before.emitted)
      const decodeSeconds = delta(sample.decodeSeconds, before.decodeSeconds)
      if (bufferSeconds !== undefined && emitted) stats.videoBufferMs = number(bufferSeconds * 1000 / emitted)
      if (decodeSeconds !== undefined && frames) stats.videoDecodeMs = number(decodeSeconds * 1000 / frames)
      const received = delta(sample.received, before.received), lost = delta(sample.lost, before.lost)
      // Late packets can reduce the cumulative loss counter. That window has no comparable rate.
      if (received !== undefined && lost !== undefined && received + lost > 0) stats.packetLossPercent = number(lost / (received + lost) * 100)
    }
  }
  return { stats, video: sample }
}

export function desktopStatsSampler(getStats: () => Promise<RTCStatsReport>, publish: (stats: DesktopStats | null) => void) {
  let generation = 0
  let pending = false
  let previous: VideoSample | undefined
  let measuredAt: number | undefined
  let lastAttempt = -Infinity

  function clear() {
    previous = undefined
    if (measuredAt === undefined) return
    measuredAt = undefined
    publish(null)
  }

  return {
    sample() {
      const started = performance.now()
      if (measuredAt !== undefined && started - measuredAt >= staleAfterMs) clear()
      if (pending || started - lastAttempt < sampleIntervalMs) return
      pending = true
      lastAttempt = started
      const requestGeneration = generation
      // getStats has no cancellation signal. Keep one request at most and never
      // wait for it in the heartbeat or accept its result after leaving the phase.
      void Promise.resolve().then(() => requestGeneration === generation ? getStats() : undefined).then(report => {
        if (!report || requestGeneration !== generation || performance.now() - started >= staleAfterMs) return
        const next = read(report, previous)
        previous = next.video
        measuredAt = started
        publish(next.stats)
      }).catch(() => {
        if (requestGeneration === generation) clear()
      }).finally(() => { pending = false })
    },
    reset() { generation++; lastAttempt = -Infinity; clear() },
  }
}
