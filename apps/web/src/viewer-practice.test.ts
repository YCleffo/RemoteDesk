import { describe, expect, it } from 'vitest'
import { center, localPoint, movePractice } from './viewer-practice'
describe('local viewer practice', () => {
  it('clamps coordinates, including nonfinite inputs', () => {
    expect(localPoint(-3, 5)).toEqual({ x: 0, y: 1 })
    expect(localPoint(NaN, Infinity)).toEqual(center)
  })
  it('moves an absolute pointer for mouse mode', () => {
    expect(movePractice('mouse', center, center, { x: .25, y: .75 }, false)).toEqual({ x: .25, y: .75 })
  })
  it('moves relatively only during a pressed trackpad gesture', () => {
    expect(movePractice('trackpad', center, { x: .25, y: .25 }, { x: .5, y: .75 }, true)).toEqual({ x: .75, y: 1 })
    expect(movePractice('trackpad', center, center, { x: 1, y: 1 }, false)).toEqual(center)
  })
  it('requires a press for touch mode and ignores view-only input', () => {
    const target = { x: .25, y: .75 }
    expect(movePractice('touch', center, center, target, true)).toEqual(target)
    expect(movePractice('touch', center, center, target, false)).toEqual(center)
    expect(movePractice('view-only', center, center, target, true)).toEqual(center)
  })
})
