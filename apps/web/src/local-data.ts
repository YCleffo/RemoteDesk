import { MAX_CLIPBOARD_BYTES, MAX_FILE_BYTES, validName } from '../../../packages/web-sdk/data'

let hashing = false

export function validDigest(value: string): boolean {
  return value.length === 64 && /^[0-9a-f]+$/.test(value)
}
export function textBytes(text: string): Uint8Array {
  // Bound UTF-16 input before allocation; reject unpaired surrogates.
  if (text.length > MAX_CLIPBOARD_BYTES || text.includes('\0')) throw new Error('invalid_text')
  for (const char of text) {
    const point = char.codePointAt(0)!
    if (point >= 0xd800 && point <= 0xdfff) throw new Error('invalid_text')
  }
  const bytes = new TextEncoder().encode(text)
  if (bytes.length > MAX_CLIPBOARD_BYTES) {
    bytes.fill(0)
    throw new Error('invalid_text')
  }
  return bytes
}

export async function hashSelectedFile(file: File, signal: AbortSignal): Promise<string> {
  signal.throwIfAborted()
  if (!validName(file.name)) throw new Error('invalid_name')
  if (!Number.isSafeInteger(file.size) || file.size < 0 || file.size > MAX_FILE_BYTES) throw new Error('invalid_size')
  if (!globalThis.crypto?.subtle) throw new Error('hash_unavailable')
  if (hashing) throw new Error('hash_busy')
  hashing = true
  let buffer: Uint8Array<ArrayBuffer> | undefined
  try {
    // WebCrypto digest is not incremental. Bound input to 100 MiB and
    // serialize operations across component remounts in this page.
    // Cancellation discards results; browser I/O/digest may finish later.
    buffer = new Uint8Array(await file.arrayBuffer())
    signal.throwIfAborted()
    if (buffer.byteLength !== file.size) throw new Error('invalid_size')
    const digest = await crypto.subtle.digest('SHA-256', buffer)
    signal.throwIfAborted()
    return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')
  } finally {
    buffer?.fill(0)
    hashing = false
  }
}
