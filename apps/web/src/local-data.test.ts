import { describe, expect, it, vi } from 'vitest'
import { hashSelectedFile, textBytes, validDigest } from './local-data'
import { MAX_FILE_BYTES, MAX_CLIPBOARD_BYTES } from '../../../packages/web-sdk/data'

describe('local-only data tools', () => {
  it('hashes explicit file content and an empty file', async () => {
    const signal = new AbortController().signal
    expect(await hashSelectedFile(new File(['abc'], 'test.txt'), signal)).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')
    expect(await hashSelectedFile(new File([], 'empty.txt'), signal)).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855')
  })
  it('rejects invalid metadata before reading bytes', async () => {
    for (const [name, size] of [['CON.txt', 1], ['valid.bin', MAX_FILE_BYTES + 1]]) {
      const read = vi.fn()
      const file = { name, size, arrayBuffer: read } as unknown as File
      await expect(hashSelectedFile(file, new AbortController().signal)).rejects.toBeDefined()
      expect(read).not.toHaveBeenCalled()
    }
  })
  it('does not read a canceled selection', async () => {
    const controller = new AbortController()
    controller.abort()
    const read = vi.fn()
    await expect(hashSelectedFile({ name: 'a.txt', size: 1, arrayBuffer: read } as unknown as File, controller.signal)).rejects.toBeDefined()
    expect(read).not.toHaveBeenCalled()
  })
  it('discards results after cancellation during reading', async () => {
    const controller = new AbortController()
    const payload = new Uint8Array([1, 2, 3])
    const file = { name: 'a.txt', size: 3, arrayBuffer: async () => { controller.abort(); return payload.buffer } } as unknown as File
    await expect(hashSelectedFile(file, controller.signal)).rejects.toBeDefined()
    expect(Array.from(payload)).toEqual([0, 0, 0])
  })
  it('bounds concurrent reads even after cancellation until the first read settles', async () => {
    const c = new AbortController()
    let finish!: (data: ArrayBuffer) => void
    const first = { name: 'a.txt', size: 1, arrayBuffer: () => new Promise<ArrayBuffer>(resolve => { finish = resolve }) } as unknown as File
    const pending = hashSelectedFile(first, c.signal)
    const rejected = expect(pending).rejects.toBeDefined()
    c.abort()
    const read = vi.fn()
    await expect(hashSelectedFile({ name: 'b.txt', size: 1, arrayBuffer: read } as unknown as File, new AbortController().signal)).rejects.toThrow('hash_busy')
    expect(read).not.toHaveBeenCalled()
    finish(new Uint8Array([1]).buffer)
    await rejected
    expect(await hashSelectedFile(new File(['abc'], 'test.txt'), new AbortController().signal)).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')
  })

  it('validates digest shape and exact UTF-8 size', () => {
    expect(validDigest('a'.repeat(64))).toBe(true)
    expect(validDigest('A'.repeat(64))).toBe(false)
    expect(validDigest('a'.repeat(64) + '\n')).toBe(false)
    expect(textBytes('Привет').length).toBe(12)
    expect(textBytes('é'.repeat(MAX_CLIPBOARD_BYTES / 2)).length).toBe(MAX_CLIPBOARD_BYTES)
    for (const text of ['a\0b', '\ud800', 'é'.repeat(MAX_CLIPBOARD_BYTES / 2 + 1)]) {
      expect(() => textBytes(text)).toThrow('invalid_text')
    }
  })
})
