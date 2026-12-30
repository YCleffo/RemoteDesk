import { describe, expect, it } from 'vitest'
import { initialZoom, videoPoint, wheelSteps, zoomBetween } from './desktop-input'

it('accumulates precise wheel deltas, bounds both axes and clears stale scroll', () => {
  const wheel = wheelSteps()
  expect(wheel.sample(0, 35, 0, 0)).toBeUndefined()
  expect(wheel.sample(80, 45, 0, 10)).toEqual({ x: 1, y: -1 })
  expect(wheel.sample(-3, 6, 1, 15)).toEqual({ x: -1, y: -2 })
  expect(wheel.sample(50, -50, 2, 20)).toEqual({ x: 4, y: 4 })
  expect(wheel.sample(0, -65, 0, 30)).toBeUndefined()
  expect(wheel.sample(0, -30, 0, 500)).toBeUndefined()
  wheel.reset()
  expect(wheel.sample(0, -60, 0, 510)).toBeUndefined()
  expect(wheel.sample(0, 80, 0, 520)).toEqual({ x: 0, y: -1 })
})

const viewport = { x: 400, y: 600 }, content = { x: 400, y: 225 }

describe('local pinch zoom', () => {
  it('keeps the gesture anchor still and clamps panning to the image', () => {
    const anchor = { x: 80, y: 20 }
    const zoom = zoomBetween(initialZoom, 4, anchor, anchor, viewport, content)
    expect(zoom).toEqual({ scale: 4, x: -240, y: -60 })
    expect(zoomBetween(zoom, 1, anchor, { x: 980, y: -900 }, viewport, content)).toEqual({ scale: 4, x: 600, y: -150 })
    expect(zoomBetween(zoom, 0.1, anchor, anchor, viewport, content)).toEqual(initialZoom)
  })

  it('maps remote pointer coordinates through the transformed video', () => {
    const rect = { left: -200, top: -300, width: 800, height: 1200 }
    expect(videoPoint(rect, 1600, 900, 200, 300)).toEqual({ x: 32768, y: 32768 })
    expect(videoPoint(rect, 1600, 900, 200, 10)).toBeUndefined()
  })
})
