import { afterEach, describe, expect, it, vi } from 'vitest'
import { keys, keyLabel, mainRows, navigation, numpad, phoneModifiers, phoneMain, phoneFunctions, supportedKey, type KeyCode } from './desktop-input'
import { keyTouches, screenKeys, textEvents } from './keyboard'
import type { Input } from './desktop'

function keyboard() {
  const sent: Input[] = []
  const held = new Set<KeyCode>()
  return { ...screenKeys(e => sent.push(e), held), held, sent }
}
afterEach(() => vi.useRealTimers())

describe('physical Windows keyboard', () => {
  it('binds every allowed code to a single on-screen key', () => {
    const layout = [...mainRows.flat(), ...navigation, ...numpad]
    expect(layout).toHaveLength(104)
    expect(new Set(layout)).toEqual(new Set(Object.keys(keys)))
    const phone = [...phoneModifiers, ...phoneMain, ...phoneFunctions, ...navigation, ...numpad]
    expect(phone).toHaveLength(layout.length)
    expect(new Set(phone)).toEqual(new Set(layout))
    expect(numpad).toHaveLength(17)
    expect(numpad.every(code => !supportedKey(code, 1))).toBe(true)
    expect(supportedKey('toString')).toBe(false)
    expect(supportedKey('F01')).toBe(false)
    expect(keyLabel('KeyQ', 'ru', false)).toBe('Й')
    expect(keyLabel('Digit3', 'ru', true)).toBe('№')
    expect(keyLabel('Digit3', 'en', true)).toBe('#')
    expect(keys.Enter.scan).toBe(keys.NumpadEnter.scan)
    expect(keys.NumpadEnter.extended).toBe(true)
    expect(keys.Numpad1.scan).not.toBe(keys.Digit1.scan)
  })
  const chords: [KeyCode, KeyCode][] = [
    ['ControlLeft', 'KeyC'], ['ControlRight', 'KeyV'], ['ControlLeft', 'KeyZ'],
    ['ShiftRight', 'ArrowLeft'], ['AltLeft', 'Tab'], ['MetaLeft', 'KeyE'], ['MetaRight', 'ArrowUp'],
  ]
  it.each(chords)('latches %s for one %s chord and releases it last', (modifier, key) => {
    const k = keyboard()
    k.down(modifier, 1); k.up(1); k.down(key, 2); k.up(2)
    expect(k.sent).toEqual([
      { t: 'key', code: modifier, down: true }, { t: 'key', code: key, down: true },
      { t: 'key', code: key, down: false }, { t: 'key', code: modifier, down: false },
    ])
    expect(k.held.size).toBe(0)
  })
  it('keeps a held modifier across chords and cancels repeat when focus is lost', () => {
    vi.useFakeTimers()
    const k = keyboard()
    k.down('ControlLeft', 1); k.down('KeyC', 2); k.up(2)
    expect([...k.held]).toEqual(['ControlLeft'])
    k.down('ArrowRight', 3)
    vi.advanceTimersByTime(600)
    expect(k.sent.filter(e => e.t === 'key' && e.code === 'ArrowRight')).toHaveLength(4)
    k.release()
    vi.advanceTimersByTime(800); k.up(1); k.up(3)
    expect(k.sent.at(-1)).toEqual({ t: 'release' })
    expect(vi.getTimerCount()).toBe(0)
    expect(k.held.size).toBe(0)
  })
  it('does not repeat toggles and unlatches when tapped again', () => {
    vi.useFakeTimers()
    const k = keyboard()
    k.down('AltRight', 1); k.up(1); k.down('AltRight', 1); k.up(1)
    k.down('NumLock', 1); vi.advanceTimersByTime(1000); k.up(1)
    expect(k.sent).toHaveLength(4)
    expect(k.held.size).toBe(0)
  })
  it('scrolls before a touch is committed, preserves chord order and cancels orphaned holds', () => {
    vi.useFakeTimers()
    const k = keyboard(), touch = keyTouches(k)
    touch.down('KeyW', 1, 10, 50)
    touch.move(1, 10, 37)
    touch.up(1)
    expect(k.sent).toEqual([{ t: 'release' }])
    touch.down('ControlLeft', 1, 0, 0)
    touch.down('KeyZ', 2, 10, 5)
    touch.up(2); touch.up(1)
    expect(k.sent.slice(1)).toEqual([
      { t: 'key', code: 'ControlLeft', down: true }, { t: 'key', code: 'KeyZ', down: true },
      { t: 'key', code: 'KeyZ', down: false }, { t: 'key', code: 'ControlLeft', down: false },
    ])
    touch.down('ArrowLeft', 1, 2, 3)
    vi.advanceTimersByTime(155)
    expect(k.held.has('ArrowLeft')).toBe(true)
    touch.lost(1)
    vi.advanceTimersByTime(1000)
    expect(k.sent.at(-1)).toEqual({ t: 'release' })
    expect(k.held.size).toBe(0)
    expect(vi.getTimerCount()).toBe(0)
  })
  it('keeps Unicode separate and never splits UTF-16 surrogate pairs', () => {
    const text = 'я'.repeat(47) + '🌍English'
    expect(textEvents(text)).toEqual([{ t: 'text', text: 'я'.repeat(47) }, { t: 'text', text: '🌍English' }])
    for (const bad of ['', 'a\u0000b', '\ud800', 'x'.repeat(241)]) expect(textEvents(bad)).toEqual([])
  })
})
