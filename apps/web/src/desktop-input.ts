import schema from '../../../packages/protocol/keys.json'

export type KeyCode = keyof typeof schema
export type KeySpec = {
  scan: number; extended?: boolean; virtual?: boolean; version?: number
  modifier?: boolean; repeat?: boolean; en: string; ru?: string; shift?: string; ruShift?: string
}
export const keys: Readonly<Record<KeyCode, KeySpec>> = schema
export type KeyboardVersion = 1 | 2
export function supportedKey(code: string, version: KeyboardVersion = 2): code is KeyCode {
  return Object.hasOwn(keys, code) && (keys[code as KeyCode].version ?? 1) <= version
}
export function keyLabel(code: KeyCode, language: 'en' | 'ru', shifted: boolean) {
  const key = keys[code]
  if (language === 'ru') {
    if (shifted && key.ruShift) return key.ruShift
    if (key.ru) return key.ru
  }
  return (shifted && key.shift) || key.en
}
export const mainRows: KeyCode[][] = [
  ['Escape', 'F1', 'F2', 'F3', 'F4', 'F5', 'F6', 'F7', 'F8', 'F9', 'F10', 'F11', 'F12'],
  ['Backquote', 'Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8', 'Digit9', 'Digit0', 'Minus', 'Equal', 'Backspace'],
  ['Tab', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyO', 'KeyP', 'BracketLeft', 'BracketRight', 'Backslash'],
  ['CapsLock', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH', 'KeyJ', 'KeyK', 'KeyL', 'Semicolon', 'Quote', 'Enter'],
  ['ShiftLeft', 'KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyB', 'KeyN', 'KeyM', 'Comma', 'Period', 'Slash', 'ShiftRight'],
  ['ControlLeft', 'MetaLeft', 'AltLeft', 'Space', 'AltRight', 'MetaRight', 'ContextMenu', 'ControlRight'],
]
export const navigation: KeyCode[] = [
  'PrintScreen', 'ScrollLock', 'Pause', 'Insert', 'Home', 'PageUp', 'Delete', 'End', 'PageDown',
  'ArrowUp', 'ArrowLeft', 'ArrowDown', 'ArrowRight',
]
export const numpad: KeyCode[] = [
  'NumLock', 'NumpadDivide', 'NumpadMultiply', 'NumpadSubtract',
  'Numpad7', 'Numpad8', 'Numpad9', 'NumpadAdd', 'Numpad4', 'Numpad5', 'Numpad6',
  'Numpad1', 'Numpad2', 'Numpad3', 'NumpadEnter', 'Numpad0', 'NumpadDecimal',
]

// Regroup the same physical keys on narrow screens. Modifiers stay reachable
// in every key section, including navigation and the separate keypad.
export const phoneModifiers: KeyCode[] = [
  'ControlLeft', 'MetaLeft', 'AltLeft', 'ShiftLeft',
  'ControlRight', 'MetaRight', 'AltRight', 'ShiftRight',
]
export const phoneMain: KeyCode[] = [
  ...mainRows.slice(2, 5).flat().filter(code => !keys[code].modifier), 'Backspace', 'Space',
]
export const phoneFunctions: KeyCode[] = [
  ...mainRows.slice(0, 2).flat().filter(code => code !== 'Backspace'), 'ContextMenu',
]
export function videoPoint(rect: Pick<DOMRect, 'left' | 'top' | 'width' | 'height'>, width: number, height: number, x: number, y: number, clamp = false) {
  if (width <= 0 || height <= 0 || rect.width <= 0 || rect.height <= 0) return undefined
  const scale = Math.min(rect.width / width, rect.height / height)
  const w = width * scale, h = height * scale
  const u = (x - rect.left - (rect.width - w) / 2) / w
  const v = (y - rect.top - (rect.height - h) / 2) / h
  if (!clamp && (u < 0 || u > 1 || v < 0 || v > 1)) return undefined
  return { x: Math.round(Math.max(0, Math.min(1, u)) * 65535), y: Math.round(Math.max(0, Math.min(1, v)) * 65535) }
}

export type Zoom = { scale: number; x: number; y: number }
export const initialZoom: Readonly<Zoom> = { scale: 1, x: 0, y: 0 }

// Precision touchpads emit a stream of fractional CSS pixels. Preserve the
// remainder within a gesture instead of turning each pixel into a Windows tick.
export function wheelSteps() {
  let x = 0, y = 0, last = -Infinity
  function reset() { x = y = 0; last = -Infinity }
  function sample(dx: number, dy: number, mode: number, now: number) {
    if (now - last > 200) reset()
    last = now
    const units = mode === 1 ? 1 / 3 : mode === 2 ? 4 : 1 / 80
    const add = (carry: number, delta: number) => (carry * delta < 0 ? 0 : carry) + delta * units
    x = add(x, dx)
    y = add(y, -dy)
    const step = (value: number) => Math.max(-4, Math.min(4, Math.trunc(value))) || 0
    const result = { x: step(x), y: step(y) }
    x %= 1
    y %= 1
    return result.x || result.y ? result : undefined
  }
  return { reset, sample }
}
type Point = { x: number; y: number }

export function zoomBetween(start: Zoom, ratio: number, anchor: Point, center: Point, viewport: Point, content: Point): Zoom {
  const scale = Math.max(1, Math.min(5, start.scale * ratio))
  const factor = scale / start.scale
  const bound = (n: number, screen: number, image: number) => {
    const limit = Math.max(0, (image * scale - screen) / 2)
    if (!limit) return 0
    return Math.max(-limit, Math.min(limit, n))
  }
  return {
    scale,
    x: bound(center.x - (anchor.x - start.x) * factor, viewport.x, content.x),
    y: bound(center.y - (anchor.y - start.y) * factor, viewport.y, content.y),
  }
}
