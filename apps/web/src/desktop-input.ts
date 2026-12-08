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
