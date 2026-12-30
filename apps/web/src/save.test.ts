import { afterEach, describe, expect, it, vi } from 'vitest'
import { memoryLimit } from './desktop-data'
import { chooseDestination, saveBlob, saveImage } from './save'

afterEach(() => vi.unstubAllGlobals())

function destination() {
  const writer = { write: vi.fn(async (_data: Blob) => {}), abort: vi.fn(async () => {}), close: vi.fn(async () => {}) }
  const handle = { createWritable: vi.fn(async () => writer) } as unknown as FileSystemFileHandle
  return { writer, handle }
}

describe('local destination', () => {
  it('uses the ordinary download path within the browser memory limit', async () => {
    vi.stubGlobal('window', { location: { search: '' } })
    expect(await chooseDestination('a', memoryLimit)).toBeUndefined()
    await expect(chooseDestination('large', memoryLimit + 1)).rejects.toThrow('picker_required')
  })
  it('requests a destination on the user gesture, before rendering a native snapshot', async () => {
    const { writer, handle } = destination()
    const showSaveFilePicker = vi.fn(async () => handle)
    vi.stubGlobal('window', { location: { search: '?client=native' }, showSaveFilePicker })
    const png = new Blob(['sample'], { type: 'image/png' })
    const job = saveImage(Promise.resolve(png), 'кадр.png', () => true)
    expect(showSaveFilePicker).toHaveBeenCalledWith({ suggestedName: 'кадр.png' })
    await job
    expect(writer.write).toHaveBeenCalledWith(png)
    expect(writer.close).toHaveBeenCalledOnce()
    expect(writer.abort).not.toHaveBeenCalled()
  })
  it('distinguishes cancellation from a denied or absent file picker', async () => {
    const location = { search: '?client=native' }
    vi.stubGlobal('window', { location })
    await expect(chooseDestination('a')).rejects.toThrow('native_save_unavailable')
    const showSaveFilePicker = vi.fn().mockRejectedValueOnce(new DOMException('cancel', 'AbortError')).mockRejectedValueOnce(new Error('denied'))
    vi.stubGlobal('window', { location, showSaveFilePicker })
    await expect(chooseDestination('a')).rejects.toMatchObject({ name: 'AbortError' })
    await expect(chooseDestination('a')).rejects.toThrow('picker_denied')
  })
  it('aborts before publication after revocation or a failed disk write', async () => {
    const { writer, handle } = destination()
    let allowed = true
    writer.write.mockImplementationOnce(async () => { allowed = false })
    await expect(saveBlob(handle, new Blob(), () => allowed)).rejects.toThrow('ended')
    writer.write.mockRejectedValueOnce(new Error('disk full'))
    await expect(saveBlob(handle, new Blob(), () => true)).rejects.toThrow('disk full')
    expect(writer.abort).toHaveBeenCalledTimes(2)
    expect(writer.close).not.toHaveBeenCalled()
  })
})
