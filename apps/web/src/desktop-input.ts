export function videoPoint(rect: Pick<DOMRect, 'left' | 'top' | 'width' | 'height'>, width: number, height: number, x: number, y: number, clamp = false) {
  if (width <= 0 || height <= 0 || rect.width <= 0 || rect.height <= 0) return undefined
  const scale = Math.min(rect.width / width, rect.height / height)
  const w = width * scale, h = height * scale
  const u = (x - rect.left - (rect.width - w) / 2) / w
  const v = (y - rect.top - (rect.height - h) / 2) / h
  if (!clamp && (u < 0 || u > 1 || v < 0 || v > 1)) return undefined
  return { x: Math.round(Math.max(0, Math.min(1, u)) * 65535), y: Math.round(Math.max(0, Math.min(1, v)) * 65535) }
}

export function supportedKey(code: string): boolean {
  return /^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-2])|Arrow(Left|Right|Up|Down)|Shift(Left|Right)|Control(Left|Right)|Alt(Left|Right)|Enter|Escape|Tab|Backspace|Space|Insert|Delete|Home|End|PageUp|PageDown|Minus|Equal|BracketLeft|BracketRight|Backslash|Semicolon|Quote|Backquote|Comma|Period|Slash)$/.test(code)
}

export type Zoom = { scale: number; x: number; y: number }
export const initialZoom: Readonly<Zoom> = { scale: 1, x: 0, y: 0 }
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
