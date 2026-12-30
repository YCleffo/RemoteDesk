import { sha256 } from '@noble/hashes/sha2.js'
import { bytesToHex } from '@noble/hashes/utils.js'
import { chunkSize, validComponent, type ClipFormat, type ClipRequest, type DataPeer } from './desktop-data'
import { MAX_CLIPBOARD_BYTES, textBytes } from './local-data'

export const imageLimit = 4 * 1024 ** 2
export type CopiedFile = { path: string[]; size: number; version: string }

function checkImage(bytes: Uint8Array) {
  const magic = [137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82]
  if (bytes.length < 33 || magic.some((v, i) => v !== bytes[i])) throw Error('unsupported')
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const width = view.getUint32(16), height = view.getUint32(20)
  if (!width || !height || width > 8192 || height > 8192 || width * height > 4194304) throw Error('clipboard_limit')
}
export async function checkedImage(image: Blob) {
  if (!image.size || image.size > imageLimit) throw Error('clipboard_limit')
  const bytes = new Uint8Array(await image.arrayBuffer())
  checkImage(bytes)
  return bytes
}

export function clipboard(peer: DataPeer, signal: AbortSignal) {
  async function call(request: ClipRequest, bytes?: Uint8Array) {
    signal.throwIfAborted()
    if (!peer.rights.clipboard) throw Error('denied')
    if (request.action === 'copyFile' || request.action === 'files') {
      if (!peer.rights.list || !peer.rights.read) throw Error('denied')
    }
    const reply = await peer.request({ op: 'clipboard', request }, signal, bytes)
    signal.throwIfAborted()
    return reply
  }

  async function exchange(format: ClipFormat, outgoing?: Uint8Array) {
    let started = false
    let received: Uint8Array<ArrayBuffer> | undefined
    try {
      const limit = format === 'text' ? MAX_CLIPBOARD_BYTES : imageLimit
      if (outgoing && (!outgoing.length || outgoing.length > limit)) throw Error('clipboard_limit')
      const { meta } = await call(outgoing ? { action: 'send', format, size: outgoing.length } : { action: 'receive', format })
      started = true
      const size = meta.size
      if (typeof size !== 'number' || !Number.isSafeInteger(size) || size <= 0 || size > limit ||
        (outgoing && outgoing.length !== size)) throw Error('invalid_reply')
      if (!outgoing) received = new Uint8Array(size)
      for (let offset = 0; offset < size; offset += chunkSize) {
        const end = Math.min(offset + chunkSize, size)
        const chunk = await call({ action: 'chunk', offset }, outgoing?.subarray(offset, end))
        if (chunk.meta.offset !== end || chunk.bytes.length !== (outgoing ? 0 : end - offset)) throw Error('invalid_reply')
        received?.set(chunk.bytes, offset)
      }
      const digest = bytesToHex(sha256(outgoing ?? received!))
      const result = await call({ action: 'finish', digest })
      if (result.meta.digest !== digest) throw Error('integrity')
      started = false
      return received
    } finally {
      outgoing?.fill(0)
      if (started) {
        received?.fill(0)
        // A cancelled gesture may have invalidated its own signal.
        void peer.request({ op: 'clipboard', request: { action: 'cancel' } }, AbortSignal.timeout(1500)).catch(() => undefined)
      }
    }
  }

  async function receiveText() {
    const bytes = (await exchange('text'))!
    try {
      const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes)
      if (text.includes('\0')) throw Error('invalid_text')
      return text
    } finally { bytes.fill(0) }
  }
  async function receiveImage() {
    const bytes = (await exchange('png'))!
    try {
      checkImage(bytes)
      return new Blob([bytes], { type: 'image/png' })
    } finally { bytes.fill(0) }
  }
  async function files(): Promise<CopiedFile[]> {
    const { files } = (await call({ action: 'files' })).meta
    if (!Array.isArray(files) || !files.length || files.length > 8 || !files.every(file =>
      Array.isArray(file?.path) && file.path.length && file.path.length <= 16 &&
      file.path.every((name: unknown) => typeof name === 'string' && validComponent(name)) &&
      Number.isSafeInteger(file.size) && file.size >= 0 && typeof file.version === 'string' &&
      /^[a-f\d-]{1,128}$/i.test(file.version))) throw Error('invalid_reply')
    return files
  }
  return {
    receiveText, receiveImage, files,
    sendText: async (text: string) => { await exchange('text', textBytes(text)) },
    sendImage: async (image: Blob) => { await exchange('png', await checkedImage(image)) },
    copyFile: async (path: string[], version: string) => { await call({ action: 'copyFile', path, version }) },
  }
}
