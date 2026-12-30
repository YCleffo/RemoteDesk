import { describe, expect, it } from 'vitest'
import { supportedKey, videoPoint } from './desktop-input'

describe('desktop viewport', () => {
  const vertical = { left: 0, top: 100, width: 360, height: 640 }
  it('ignores taps in letterboxing and maps pixels through portrait rotation', () => {
    expect(videoPoint(vertical, 1280, 720, 30, 120)).toBeUndefined()
    expect(videoPoint(vertical, 1280, 720, 180, 420)).toEqual({x: 32768, y: 32768})
    expect(videoPoint(vertical, 1280, 720, 999, 200, true)).toEqual({x: 65535, y: 0})
    expect(videoPoint({ left: 10, top: 0, width: 640, height: 360 }, 1280, 720, 650, 360)).toEqual({x: 65535, y: 65535})
    expect(videoPoint(vertical, 0, 0, 180, 420)).toBeUndefined()
  })
  it('does not forward unsupported system keys', () => {
    expect(supportedKey('ControlLeft')).toBe(true)
    expect(supportedKey('F12')).toBe(true)
    expect(supportedKey('F13')).toBe(false)
    expect(supportedKey('MetaLeft', 1)).toBe(false)
    expect(supportedKey('MetaLeft', 2)).toBe(true)
    expect(supportedKey('Fn')).toBe(false)
  })
})

