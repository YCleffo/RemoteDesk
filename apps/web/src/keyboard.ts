import { keys, type KeyCode } from './desktop-input'
import type { Input } from './desktop'

const padPreference = 'remotedesk.numpad'
let ephemeralPad: boolean | undefined
export function readPad() {
  if (ephemeralPad !== undefined) return ephemeralPad
  try { return localStorage.getItem(padPreference) !== 'hidden' } catch { return true }
}
export function rememberPad(visible: boolean) {
  try {
    localStorage.setItem(padPreference, visible ? 'visible' : 'hidden')
    ephemeralPad = undefined
  } catch { ephemeralPad = visible }
}

// A tapped modifier applies to one chord. A physically held modifier spans chords.
export function screenKeys(send: (event: Input) => void, pressed: Set<KeyCode>) {
  const fingers = new Map<number, KeyCode>()
  const latched = new Set<KeyCode>()
  const used = new Set<KeyCode>()
  const timers = new Map<KeyCode, ReturnType<typeof setTimeout>>()
  function press(code: KeyCode) {
    pressed.add(code)
    send({ t: 'key', code, down: true })
  }
  function lift(code: KeyCode) {
    clearTimeout(timers.get(code))
    timers.delete(code)
    latched.delete(code)
    used.delete(code)
    if (pressed.delete(code)) send({ t: 'key', code, down: false })
  }
  function release() {
    for (const timer of timers.values()) clearTimeout(timer)
    timers.clear()
    fingers.clear()
    pressed.clear()
    latched.clear()
    used.clear()
    send({ t: 'release' })
  }
  function down(code: KeyCode, finger: number) {
    if (fingers.has(finger)) return
    if (latched.has(code)) { lift(code); return }
    if (pressed.has(code)) return
    if (pressed.size >= 16) { release(); return }
    fingers.set(finger, code)
    if (!keys[code].modifier) {
      for (const key of pressed) if (keys[key].modifier) used.add(key)
    }
    press(code)
    if (keys[code].repeat) {
      const repeat = () => {
        if (!pressed.has(code)) return
        press(code)
        timers.set(code, setTimeout(repeat, 66))
      }
      timers.set(code, setTimeout(repeat, 450))
    }
  }
  function up(finger: number) {
    const code = fingers.get(finger)
    if (!code) return
    fingers.delete(finger)
    if (keys[code].modifier && !used.has(code)) { latched.add(code); return }
    lift(code)
    if (![...pressed].some(key => !keys[key].modifier)) {
      for (const key of latched) lift(key)
    }
  }
  return { down, up, release, captured: (finger: number) => fingers.has(finger) }
}

// A swipe through a scrollable keyboard must not immediately type a key.
// Commit a tap on lift, a hold after the threshold, and chords in press order.
export function keyTouches(keys: ReturnType<typeof screenKeys>) {
  const pending = new Map<number, { code: KeyCode; x: number; y: number; timer: ReturnType<typeof setTimeout> }>()
  function commit(id: number) {
    const touch = pending.get(id)
    if (!touch) return
    clearTimeout(touch.timer)
    pending.delete(id)
    keys.down(touch.code, id)
  }
  function down(code: KeyCode, id: number, x: number, y: number) {
    for (const first of pending.keys()) commit(first)
    pending.set(id, { code, x, y, timer: setTimeout(() => commit(id), 150) })
  }
  function release() {
    for (const touch of pending.values()) clearTimeout(touch.timer)
    pending.clear()
    keys.release()
  }
  function move(id: number, x: number, y: number) {
    const touch = pending.get(id)
    if (touch && Math.hypot(x - touch.x, y - touch.y) >= 8) release()
  }
  function up(id: number) { commit(id); keys.up(id) }
  function lost(id: number) { if (pending.has(id) || keys.captured(id)) release() }
  return { down, move, up, lost, release }
}

export function textEvents(text: string): Input[] {
  if (!text || text.length > 240 || /[\p{Cc}\p{Cs}]/u.test(text)) return []
  const packets: Input[] = []
  let chunk = ''
  for (const char of text) {
    if (chunk.length + char.length > 48) {
      packets.push({ t: 'text', text: chunk })
      chunk = ''
    }
    chunk += char
  }
  if (chunk) packets.push({ t: 'text', text: chunk })
  return packets
}
