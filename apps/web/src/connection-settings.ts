import { defineStore } from 'pinia'
import { reactive, ref, watch } from 'vue'
import { profiles, type Profile } from './desktop-media'

export const routes = {
  auto: 'Автоматический ICE',
  direct: 'Только напрямую',
  relay: 'Только TURN',
  udp: 'TURN по UDP',
  tcp: 'TURN по TCP',
  tls: 'TURN по TLS',
} as const
export const frameRates = ['30', '24', '20', '15', '10'] as const
export const bitrates = ['0', '500', '750', '1000', '1500', '2000', '2500', '3000', '4000'] as const
export const buffers = ['auto', '0', '30', '60', '100', '150', '250'] as const
export type Route = keyof typeof routes
export type VideoPreferences = {
  profile: Profile
  fps: typeof frameRates[number]
  bitrate: typeof bitrates[number]
  buffer: typeof buffers[number]
  software: boolean
}
export type Preferences = VideoPreferences & {
  route: Route
  fullscreen: boolean
  pointer: 'direct' | 'trackpad'
}
export const defaults: Readonly<Preferences> = {
  route: 'auto', profile: 'auto', fps: '30', bitrate: '0', buffer: '60',
  software: false, fullscreen: true, pointer: 'direct',
}
const key = 'remotedesk.connection.v1'

// Only display, input-mode and transport preferences are local. No device,
// signal description, credential or access grant belongs in these settings.
export function parsePreferences(raw: string | null): Preferences {
  const result = { ...defaults }
  try {
    const data = JSON.parse(raw || '{}')
    if (!data || typeof data !== 'object') return result
    if (typeof data.route === 'string' && Object.hasOwn(routes, data.route)) result.route = data.route
    if (typeof data.profile === 'string' && Object.hasOwn(profiles, data.profile)) result.profile = data.profile
    if (frameRates.includes(data.fps)) result.fps = data.fps
    if (bitrates.includes(data.bitrate)) result.bitrate = data.bitrate
    if (buffers.includes(data.buffer)) result.buffer = data.buffer
    if (typeof data.software === 'boolean') result.software = data.software
    if (typeof data.fullscreen === 'boolean') result.fullscreen = data.fullscreen
    if (data.pointer === 'trackpad') result.pointer = data.pointer
  } catch { /* ignore malformed local settings */ }
  return result
}

export const useConnectionSettings = defineStore('connection', () => {
  const temporary = ref(false)
  let stored: string | null = null
  try { stored = localStorage.getItem(key) } catch { temporary.value = true }
  const prefs = reactive(parsePreferences(stored))
  watch(prefs, () => {
    try { localStorage.setItem(key, JSON.stringify(prefs)); temporary.value = false }
    catch { temporary.value = true }
  })
  function reset(live: boolean) {
    const preserve = live ? { route: prefs.route, fullscreen: prefs.fullscreen, pointer: prefs.pointer } : {}
    Object.assign(prefs, defaults, preserve)
  }
  return { prefs, temporary, reset }
})

export function iceConfiguration(servers: RTCIceServer[], route: Route): RTCConfiguration {
  const relay = route !== 'auto' && route !== 'direct'
  const iceServers = servers.flatMap(server => {
    const allowed = [server.urls].flat().filter(url => {
      if (/^stun:/.test(url)) return !relay
      if (!/^turns?:/.test(url) || !server.username || !server.credential || route === 'direct') return false
      if (route === 'auto') return true
      if (route === 'relay') return /^turns?:/.test(url)
      if (route === 'tls') return /^turns:/.test(url)
      if (route === 'tcp') return /^turn:/.test(url) && url.endsWith('?transport=tcp')
      return /^turn:/.test(url) && !url.endsWith('?transport=tcp')
    })
    if (!allowed.length) return []
    return route === 'direct' ? [{ urls: allowed }] : [{ ...server, urls: allowed }]
  })
  if (relay && !iceServers.length) throw Error(route === 'relay' ? 'turn_not_configured' : 'turn_protocol_unavailable')
  return { iceServers, iceTransportPolicy: relay ? 'relay' : 'all', bundlePolicy: 'max-bundle' }
}

export function videoOptions(prefs: VideoPreferences, profile: Profile) {
  return {
    quality: profile === 'balanced' || profile === 'auto' ? undefined : profile,
    fps: prefs.fps === '30' ? undefined : Number(prefs.fps),
    maxKbps: prefs.bitrate === '0' ? undefined : Number(prefs.bitrate),
    software: prefs.software || undefined,
  }
}
