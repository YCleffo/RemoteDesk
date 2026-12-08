/** Pure metadata validation. No file or clipboard I/O. */
export const MAX_FILE_BYTES = 100 * 1024 * 1024
export const MAX_CLIPBOARD_BYTES = 64 * 1024
export const MAX_CHUNK_BYTES = 64 * 1024
export type Direction = 'browser_to_device' | 'device_to_browser'
export type Offer =
  | { kind: 'file'; direction: Direction; name: string; size: number; sha256: string }
  | { kind: 'clipboard_text'; direction: Direction; size: number; sha256: string }

export function validName(name: unknown): name is string {
  if (typeof name !== 'string' || name.length < 1 || name.length > 128 ||
      !/^[A-Za-z0-9][A-Za-z0-9 ._-]*$/.test(name) ||
      /[^A-Za-z0-9 ._-]/.test(name) || /[ .]$/.test(name)) return false
  const stem = name.split('.')[0]!.trimEnd().toUpperCase()
  return !/^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$/.test(stem)
}
export function validOffer(value: unknown): value is Offer {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false
  const o = value as Record<string, unknown>
  const common = ['kind', 'direction', 'size', 'sha256']
  const keys = o.kind === 'file' ? [...common, 'name'] : common
  if (Object.keys(o).length !== keys.length || !keys.every(k => Object.hasOwn(o,k))) return false
  if (o.kind !== 'file' && o.kind !== 'clipboard_text') return false
  if (o.direction !== 'browser_to_device' && o.direction !== 'device_to_browser') return false
  if (typeof o.size !== 'number' || !Number.isSafeInteger(o.size) || o.size < 0 ||
      o.size > (o.kind === 'file' ? MAX_FILE_BYTES : MAX_CLIPBOARD_BYTES)) return false
  if (typeof o.sha256 !== 'string' || o.sha256.length !== 64 || /[^0-9a-f]/.test(o.sha256)) return false
  return o.kind !== 'file' || validName(o.name)
}
