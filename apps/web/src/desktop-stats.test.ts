import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { desktopStatsSampler } from './desktop-stats'

type Entry = { id: string; type: string; [key: string]: unknown }
const report = (...entries: Entry[]) => new Map(entries.map(entry => [entry.id, entry])) as unknown as RTCStatsReport

function statsReport(timestamp: number, fields: Partial<Entry> = {}, selected = 'direct') {
  return report(
    { id: 'other', type: 'transport', selectedCandidatePairId: 'remote-relay' },
    { id: 'bundle', type: 'transport', selectedCandidatePairId: selected },
    { id: 'video', type: 'inbound-rtp', kind: 'video', transportId: 'bundle', codecId: 'h264', timestamp, ...fields },
    { id: 'audio', type: 'inbound-rtp', kind: 'audio', transportId: 'other', timestamp },
    { id: 'h264', type: 'codec', mimeType: 'video/H264' },
    { id: 'direct', type: 'candidate-pair', localCandidateId: 'host', remoteCandidateId: 'srflx', currentRoundTripTime: 0.024 },
    { id: 'local-relay', type: 'candidate-pair', localCandidateId: 'local-turn', remoteCandidateId: 'srflx' },
    { id: 'remote-relay', type: 'candidate-pair', localCandidateId: 'host', remoteCandidateId: 'remote-turn', nominated: true },
    { id: 'host', type: 'local-candidate', candidateType: 'host', address: '192.0.2.10', port: 9876 },
    { id: 'srflx', type: 'remote-candidate', candidateType: 'srflx' },
    { id: 'local-turn', type: 'local-candidate', candidateType: 'relay', protocol: 'udp', relayProtocol: 'tls' },
    { id: 'remote-turn', type: 'remote-candidate', candidateType: 'relay', protocol: 'udp' },
  )
}

beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] }))
afterEach(() => vi.useRealTimers())

it('reports the selected video pair and does not export candidate addresses', async () => {
  const getStats = vi.fn<() => Promise<RTCStatsReport>>()
    .mockResolvedValueOnce(statsReport(0, { frameWidth: 1280, frameHeight: 720 }))
    .mockResolvedValueOnce(statsReport(1000, {}, 'local-relay'))
    .mockResolvedValueOnce(statsReport(2000, {}, 'remote-relay'))
  const publish = vi.fn()
  const sampler = desktopStatsSampler(getStats, publish)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, resolution: { width: 1280, height: 720 }, codec: 'H264' })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'relay', codec: 'H264', browserRelayProtocol: 'tls' })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenLastCalledWith({ path: 'relay', codec: 'H264' })
})

it('does not infer a route from nominated pairs when no pair is selected', async () => {
  const getStats = async () => statsReport(0, {}, 'missing-pair')
  const publish = vi.fn()
  desktopStatsSampler(getStats, publish).sample()
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenCalledExactlyOnceWith({ path: 'unknown', codec: 'H264' })
})

it('computes interval rates only on a comparable stream and pair', async () => {
  const getStats = vi.fn<() => Promise<RTCStatsReport>>()
    .mockResolvedValueOnce(statsReport(8000, { framesDecoded: 10, bytesReceived: 100, packetsReceived: 10, packetsLost: 2 }))
    .mockResolvedValueOnce(statsReport(10000, { framesDecoded: 70, bytesReceived: 200100, packetsReceived: 108, packetsLost: 4 }))
    .mockResolvedValueOnce(statsReport(11000, { framesDecoded: 100, bytesReceived: 300100, packetsReceived: 160, packetsLost: 3 }))
    .mockResolvedValueOnce(statsReport(12000, { framesDecoded: 130, bytesReceived: 400100, packetsReceived: 220, packetsLost: 3 }, 'local-relay'))
    .mockResolvedValueOnce(statsReport(13000, { framesDecoded: 1, bytesReceived: 1, packetsReceived: 1, packetsLost: 0 }, 'local-relay'))
  const publish = vi.fn()
  const sampler = desktopStatsSampler(getStats, publish)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, codec: 'H264' })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, codec: 'H264', fps: 30, bitrateBps: 800000, packetLossPercent: 2 })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, codec: 'H264', fps: 30, bitrateBps: 800000 })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'relay', browserRelayProtocol: 'tls', codec: 'H264' })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenLastCalledWith({ path: 'relay', browserRelayProtocol: 'tls', codec: 'H264' })
})

it('clears stale or disconnected measurements and never publishes a late result', async () => {
  let complete!: (report: RTCStatsReport) => void
  const getStats = vi.fn<() => Promise<RTCStatsReport>>()
    .mockResolvedValueOnce(statsReport(0))
    .mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
    .mockResolvedValueOnce(statsReport(5000, {}, 'local-relay'))
  const publish = vi.fn()
  const sampler = desktopStatsSampler(getStats, publish)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(4000)
  sampler.sample()
  expect(publish).toHaveBeenLastCalledWith(null)
  sampler.reset()
  sampler.sample()
  expect(getStats).toHaveBeenCalledTimes(2)
  complete(statsReport(1000))
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenCalledTimes(2)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenLastCalledWith({ path: 'relay', browserRelayProtocol: 'tls', codec: 'H264' })
  sampler.reset()
  expect(publish).toHaveBeenLastCalledWith(null)
})

it('measures buffer and decoder time per frame and ignores reset counters', async () => {
  const getStats = vi.fn<() => Promise<RTCStatsReport>>()
    .mockResolvedValueOnce(statsReport(0, { framesDecoded: 20, totalDecodeTime: 0.125, jitterBufferDelay: 1, jitterBufferEmittedCount: 20 }))
    .mockResolvedValueOnce(statsReport(1000, { framesDecoded: 45, totalDecodeTime: 0.25, jitterBufferDelay: 2, jitterBufferEmittedCount: 45 }))
    .mockResolvedValueOnce(statsReport(2000, { framesDecoded: 2, totalDecodeTime: 0.01, jitterBufferDelay: 0.1, jitterBufferEmittedCount: 2 }))
  const publish = vi.fn()
  const sampler = desktopStatsSampler(getStats, publish)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  sampler.sample()
  await vi.advanceTimersByTimeAsync(1000)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, codec: 'H264', fps: 25, videoBufferMs: 40, videoDecodeMs: 5 })
  sampler.sample()
  await vi.advanceTimersByTimeAsync(0)
  expect(publish).toHaveBeenLastCalledWith({ path: 'direct', rttMs: 24, codec: 'H264' })
})
