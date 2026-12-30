import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { defaults, iceConfiguration, parsePreferences, useConnectionSettings, videoOptions } from './connection-settings'

beforeEach(() => setActivePinia(createPinia()))
afterEach(() => { vi.unstubAllGlobals() })

it('accepts only local preferences without copying grants or arbitrary fields', () => {
  for (const value of [null, '', '{', 'null', 'false', '[]',
    JSON.stringify({ route: 'toString', profile: '__proto__', fps: 15, bitrate: '4500', software: 1, pointer: 'mouse', fullscreen: 'false', buffer: null })]) {
    expect(parsePreferences(value)).toEqual(defaults)
  }
  const prefs = { route: 'tls', profile: 'detail', fps: '24', bitrate: '1500', software: true, pointer: 'trackpad', fullscreen: false, buffer: 'auto' }
  expect(parsePreferences(JSON.stringify({ ...prefs, audio: true, data: { list: true }, scope: 'control' }))).toEqual(prefs)
})

it('keeps live preferences in memory even if storage is disabled', async () => {
  const denied = () => { throw new Error('denied') }
  vi.stubGlobal('localStorage', { getItem: denied, setItem: denied })
  const store = useConnectionSettings()
  expect(store.temporary).toBe(true)
  Object.assign(store.prefs, { route: 'tcp', pointer: 'trackpad', fullscreen: false, profile: 'economy', software: true })
  await nextTick()
  expect(store.prefs.profile).toBe('economy')
  store.reset(true)
  expect(store.prefs).toEqual({ ...defaults, route: 'tcp', pointer: 'trackpad', fullscreen: false })
  store.reset(false)
  expect(store.prefs).toEqual(defaults)
})

it('preserves credentials only for the chosen relay and fails if it is unavailable', () => {
  const udp = ['turn:one', 'turn:two?transport=udp']
  const tcp = 'turn:three?transport=tcp'
  const tls = 'turns:four?transport=tcp'
  const relay = { urls: [...udp, tcp, tls], username: 'fixture', credential: 'fixture' }
  const servers = [{ urls: 'stun:test' }, relay]
  expect(iceConfiguration(servers, 'auto').iceTransportPolicy).toBe('all')
  expect(iceConfiguration(servers, 'direct')).toEqual({
    iceServers: [{ urls: ['stun:test'] }], iceTransportPolicy: 'all', bundlePolicy: 'max-bundle',
  })
  expect(iceConfiguration([], 'direct').iceServers).toEqual([])
  for (const [route, urls] of [['relay', relay.urls], ['udp', udp], ['tcp', [tcp]], ['tls', [tls]]] as const) {
    expect(iceConfiguration(servers, route)).toEqual({
      iceServers: [{ ...relay, urls }], iceTransportPolicy: 'relay', bundlePolicy: 'max-bundle',
    })
  }
  expect(() => iceConfiguration([], 'relay')).toThrow('turn_not_configured')
  expect(() => iceConfiguration([{ urls: tcp }], 'relay')).toThrow('turn_not_configured')
  expect(iceConfiguration([{ urls: tcp }, {urls: 'stun:test'}], 'auto').iceServers).toEqual([{urls: ['stun:test']}])
  expect(() => iceConfiguration([{ urls: tcp }], 'udp')).toThrow('turn_protocol_unavailable')
  expect(() => iceConfiguration([{ urls: tls }], 'tcp')).toThrow('turn_protocol_unavailable')
  expect(servers[1]).toEqual(relay)
})

it('only sends negotiated encoder preferences, leaving the receiver buffer local', () => {
  expect(JSON.stringify(videoOptions(defaults, 'balanced'))).toBe('{}')
  expect(videoOptions({ ...defaults, fps: '15', bitrate: '500', software: true, buffer: '0' }, 'detail'))
    .toEqual({ quality: 'detail', fps: 15, maxKbps: 500, software: true })
})
