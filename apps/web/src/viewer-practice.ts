/** Local viewer practice coordinates. No device input or network transport. */
export type PracticeMode = 'mouse' | 'trackpad' | 'touch' | 'view-only'
export type Point = { x: number; y: number }
export const center: Point = { x: 0.5, y: 0.5 }
export const modeLabels: Record<PracticeMode, string> = {
  mouse: 'Мышь',
  trackpad: 'Трекпад',
  touch: 'Касания',
  'view-only': 'Только просмотр',
}
export function localPoint(x: number, y: number): Point {
  const clamp = (value: number) => Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0.5
  return { x: clamp(x), y: clamp(y) }
}
export function movePractice(mode: PracticeMode, current: Point, from: Point, to: Point, pressed: boolean): Point {
  if (mode === 'mouse') return localPoint(to.x, to.y)
  if (mode === 'touch' && pressed) return localPoint(to.x, to.y)
  if (mode === 'trackpad' && pressed) return localPoint(current.x + to.x - from.x, current.y + to.y - from.y)
  return current
}
