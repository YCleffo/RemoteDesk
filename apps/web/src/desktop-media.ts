import type { VideoPreferences } from './connection-settings'
import type { DesktopStats } from './desktop-stats'

export const profiles = {
  auto: 'Авто',
  balanced: 'Обычное · до 720p',
  economy: 'Экономия · до 480p',
  detail: 'Детальное · до 720p',
} as const
export type Profile = keyof typeof profiles
export type VideoQuality = Exclude<Profile, 'auto'>
export type MediaOptions = { supported: boolean; audio: boolean; monitors?: number; video?: VideoPreferences }

// Only the selected media path can constrain automatic quality. A busy API
// or an idle TURN allocation says nothing about a direct video connection.
export function videoPolicy() {
  const levels = ['economy', 'balanced', 'detail'] as const
  let level = 2
  let bad = 0
  let good = 0
  let baseRtt = Infinity
  let lastChange = -Infinity
  let lastSample = -Infinity
  let path: DesktopStats['path'] = 'unknown'
  const current = () => levels[level] ?? 'detail'

  function observe(stats: DesktopStats | null, now: number, relayPressure = 0, bufferTargetMs = 0): VideoQuality {
    if (!stats || now - lastSample > 3500) {
      bad = good = 0
      baseRtt = Infinity
    }
    if (!stats || now - lastSample < 950) return current()
    if (stats.path !== path) {
      bad = good = 0
      baseRtt = Infinity
      path = stats.path
    }
    lastSample = now
    const { rttMs, packetLossPercent, videoBufferMs, videoDecodeMs, fps } = stats
    const ceiling = path !== 'relay' ? 2 : relayPressure === 2 ? 0 : relayPressure === 1 ? 1 : 2
    const slowDecode = videoDecodeMs !== undefined && fps !== undefined && fps > 0 && videoDecodeMs * fps > 900
    // Geographic latency and the requested playout buffer are not queue growth.
    if (rttMs !== undefined) baseRtt = Math.min(baseRtt, rttMs)
    const queueMs = (rttMs ?? 0) - baseRtt
    const excessBuffer = (videoBufferMs ?? 0) - bufferTargetMs
    const congested = slowDecode || queueMs >= 150 || (packetLossPercent ?? 0) >= 3 || excessBuffer >= 160
    const clear = !congested && rttMs !== undefined && queueMs <= 65 && packetLossPercent !== undefined &&
      packetLossPercent < 1 && excessBuffer < 70
    bad = congested || level > ceiling ? bad + 1 : 0
    good = clear && level < ceiling ? good + 1 : 0
    if (now - lastChange >= 8000 && ((bad >= 2 && level > 0) || good >= 8)) {
      level += bad >= 2 ? -1 : 1
      bad = good = 0
      lastChange = now
    }
    return current()
  }
  return { observe, current }
}

export function opusCodecs() {
  try {
    return globalThis.RTCRtpReceiver?.getCapabilities?.('audio')?.codecs.filter(c =>
      c.mimeType.toLowerCase() === 'audio/opus' && c.clockRate === 48_000 && c.channels === 2) ?? []
  } catch { return [] }
}
