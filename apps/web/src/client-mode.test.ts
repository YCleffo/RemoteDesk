import { describe, expect, it } from 'vitest'
import { isNativeShell } from './client-mode'
describe('native shell display mode', () => {
  it('only recognizes the fixed native entry query', () => {
    expect(isNativeShell('?client=native')).toBe(true)
    for (const q of ['', '?client=web', '?client=native&x=1', '?client=native&client=web']) {
      expect(isNativeShell(q)).toBe(false)
    }
  })
})
