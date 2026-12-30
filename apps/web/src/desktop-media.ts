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

// In auto mode degrade only after consecutive bad samples. Recover slowly
// to avoid repeated encoder resets. Missing measurements never count as good.
export function videoPolicy() {
  let effective: VideoQuality = 'balanced'
  let bad = 0
  let good = 0
  let lastChange = -Infinity
  let lastSample = -Infinity

  function observe(stats: DesktopStats | null, now: number): VideoQuality {
    if (!stats || now - lastSample > 3500) bad = good = 0
    if (!stats || now - lastSample < 950) return effective
    lastSample = now
    const { rttMs, packetLossPercent, videoBufferMs } = stats
    const congested = (rttMs ?? 0) >= 250 || (packetLossPercent ?? 0) >= 3 || (videoBufferMs ?? 0) >= 220
    const clear = rttMs !== undefined && rttMs <= 140 && packetLossPercent !== undefined &&
      packetLossPercent < 1 && (videoBufferMs ?? 0) < 130
    bad = congested ? bad + 1 : 0
    good = clear ? good + 1 : 0
    if (now - lastChange >= 8000 && ((effective === 'balanced' && bad >= 2) || (effective === 'economy' && good >= 8))) {
      effective = effective === 'balanced' ? 'economy' : 'balanced'
      bad = good = 0
      lastChange = now
    }
    return effective
  }
  return { observe, current: () => effective }
}

export function opusCodecs() {
  try {
    return globalThis.RTCRtpReceiver?.getCapabilities?.('audio')?.codecs.filter(c =>
      c.mimeType.toLowerCase() === 'audio/opus' && c.clockRate === 48_000 && c.channels === 2) ?? []
  } catch { return [] }
}
