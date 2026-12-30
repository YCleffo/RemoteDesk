import { afterEach, describe, expect, it, vi } from 'vitest'
import { DataLink, chunkSize, listFiles, sameRights, validComponent, validRights, type DataPeer, type Reply } from './desktop-data'
import { checkedImage, clipboard, imageLimit } from './clipboard'
import { transferFile } from './file-transfer'
import { dataMessage, fileQueue } from './file-queue'

const signal = new AbortController().signal
function response(meta: Reply['meta'] = {}, bytes = new Uint8Array()): Reply { return { meta, bytes } }
const upload = new File(['sample'], 'example.txt')
const task = () => ({ path: [upload.name], upload, progress: vi.fn(), paused: vi.fn() })
function peer(request: DataPeer['request'], rights: DataPeer['rights'] = { list: true, write: true }): DataPeer {
  return { request, wait: async () => undefined, rights }
}
function channel() {
  const sent: number[] = []
  const terminate = vi.fn()
  const rtc = {
    bufferedAmount: 0, readyState: 'open', close: vi.fn(), onmessage: (_: { data: ArrayBuffer }) => {},
    send(packet: Uint8Array) {
      const header = JSON.parse(new TextDecoder().decode(packet.subarray(0, packet.indexOf(10))))
      sent.push(header.command.offset)
      const data = new TextEncoder().encode(JSON.stringify({ id: header.id, ok: { offset: header.command.offset } }) + '\n')
      rtc.onmessage({ data: data.buffer })
    },
  }
  const link = new DataLink(rtc as unknown as RTCDataChannel, { list: true, write: true }, () => true, terminate)
  link.setActive(true)
  return { rtc, sent, terminate, link }
}
afterEach(() => vi.useRealTimers())

describe('desktop-data-v1 session', () => {
  it('requires explicit control, consistent capabilities and exact grant equality', () => {
    expect(validRights('view', {})).toBe(true)
    for (const r of [{ list: true }, { clipboard: true }, { read: true, list: true }]) expect(validRights('view', r)).toBe(false)
    expect(validRights('control', { write: true })).toBe(false)
    expect(validRights('control', { list: true, folders: true })).toBe(false)
    expect(validRights('control', { list: true, replace: true })).toBe(false)
    expect(validRights('control', { clipboard: true })).toBe(true)
    expect(sameRights({ list: true }, { list: true, write: false })).toBe(true)
    expect(sameRights({ list: true }, { list: true, clipboard: true })).toBe(false)
    expect(sameRights({}, { futureDataRight: true } as object)).toBe(false)
  })
  it('reserves bounded slots before backpressure and sends a short tail in order', async () => {
    vi.useFakeTimers()
    const { link, rtc, sent } = channel()
    rtc.bufferedAmount = 60000
    const send = (offset: number) => link.request({ op: 'write', transfer: 'id', offset }, signal,
      new Uint8Array(offset ? 1 : chunkSize))
    const requests = Array.from({ length: 8 }, (_, i) => send(i))
    await expect(send(8)).rejects.toThrow('busy')
    await vi.advanceTimersByTimeAsync(80)
    expect(sent).toEqual([])
    rtc.bufferedAmount = 0
    await vi.advanceTimersByTimeAsync(16)
    await Promise.all(requests)
    expect(sent).toEqual([0, 1, 2, 3, 4, 5, 6, 7])
    expect(vi.getTimerCount()).toBe(0)
    link.close()
  })
  it('never resends pending writes after loss of authorization or abort', async () => {
    vi.useFakeTimers()
    const { link, rtc, sent, terminate } = channel()
    rtc.bufferedAmount = 65536
    const stop = new AbortController()
    const write = () => link.request({ op: 'write', transfer: 'id', offset: 0 }, stop.signal, new Uint8Array(4))
    const first = write()
    await vi.advanceTimersByTimeAsync(10)
    link.setActive(false)
    await expect(first).rejects.toThrow('interrupted')
    link.setActive(true)
    const second = write()
    stop.abort()
    await expect(second).rejects.toMatchObject({ name: 'AbortError' })
    rtc.bufferedAmount = 0
    await vi.advanceTimersByTimeAsync(20)
    expect(sent).toEqual([])
    rtc.onmessage({ data: new ArrayBuffer(16385) })
    expect(terminate).toHaveBeenCalledOnce()
    link.close()
    await expect(link.wait(signal)).rejects.toThrow('ended')
  })
  it('validates path components and rejects inconsistent pages', async () => {
    for (const name of ['.', '..', '', 'a.', 'x ', 'COM1.any', 'LPT²', 'CON .txt', 'C:', 'NUL', 'a/b', 'a\\b', 'x:stream',
      '\u202efile', 'abc\0', '.RemoteDesk-part-secret', 'x'.repeat(181)]) expect(validComponent(name), name).toBe(false)
    expect(validComponent('Отчёт 2026.xlsx')).toBe(true)
    await expect(listFiles(peer(async () => response({ entries: [], next: 5 })), [], signal)).rejects.toThrow('directory_limit')
    await expect(listFiles(peer(async () => response({ entries: [{ name: '..' }], next: null })), [], signal)).rejects.toThrow('invalid_reply')
    const queue = fileQueue(peer(vi.fn()))
    const parent = Array(3).fill('я'.repeat(175))
    expect(() => queue.upload(parent, [{ path: ['file'], file: upload }])).toThrow('invalid_name')
    expect(() => queue.upload([], [{ path: ['a'], file: upload }, { path: ['..'], file: upload }])).toThrow('invalid_name')
    expect(queue.jobs).toHaveLength(0)
    queue.close()
    expect(() => queue.upload([], [{ path: ['a'], file: upload }])).toThrow('ended')
  })
  it('waits for ICE recovery before starting the next folder and respects cancellation', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] })
    const { link } = channel()
    const request = vi.fn(async () => response())
    const queue = fileQueue({ rights: { list: true, write: true, folders: true }, request, wait: link.wait.bind(link) })
    link.setActive(false)
    queue.upload([], [{ path: ['a'] }, { path: ['b'] }])
    await vi.advanceTimersByTimeAsync(7200)
    expect(request).not.toHaveBeenCalled()
    expect(queue.jobs.map(job => job.state)).toEqual(['paused', 'waiting'])
    queue.cancel(queue.jobs[0]!)
    await vi.advanceTimersByTimeAsync(10)
    expect(queue.jobs.map(job => job.state)).toEqual(['cancelled', 'paused'])
    link.setActive(true)
    await vi.advanceTimersByTimeAsync(100)
    expect(queue.jobs.map(job => job.state)).toEqual(['cancelled', 'verified'])
    expect(request).toHaveBeenCalledOnce()
    expect(request).toHaveBeenCalledWith({ op: 'mkdir', path: ['b'] }, expect.any(AbortSignal))
    queue.close()
    link.close()
  })
})

describe('verified stream recovery', () => {
  it.each(['upload', 'write', 'finish'])('reconciles a lost %s reply and authenticates the prefix', async op => {
    const job = task()
    const checkpoints: number[] = []
    let interrupted = false
    let bound = ''
    let source = ''
    const link = peer(async request => {
      if (request.op === 'upload') { bound = request.transfer; source = request.source }
      if ('transfer' in request) expect(request.transfer).toBe(bound)
      if (!interrupted && request.op === op) { interrupted = true; throw Error('interrupted') }
      switch (request.op) {
        case 'upload': return response({ size: upload.size, offset: 0 })
        case 'resume':
          expect(request.source).toBe(source)
          expect(request.digest).toMatch(/^[a-f0-9]{64}$/)
          checkpoints.push(request.offset)
          return response({ offset: request.offset })
        case 'write': return response({ offset: upload.size })
        case 'finish': return response({ digest: request.digest, size: upload.size })
        default: throw Error('unexpected')
      }
    })
    const result = await transferFile(link, job, signal)
    expect(result).toMatch(/^[a-f0-9]{64}$/)
    expect(checkpoints).toEqual([op === 'finish' ? upload.size : 0])
    expect(job.progress).toHaveBeenLastCalledWith(upload.size)
    expect(job.paused).toHaveBeenCalledWith(true)
    expect(job.paused).toHaveBeenLastCalledWith(false)
  })
  it('aborts on wrong offset, digest or source and cancels the transfer', async () => {
    for (const failure of ['offset', 'integrity', 'changed']) {
      const calls: string[] = []
      const link = peer(async command => {
        calls.push(command.op)
        if (command.op === 'upload') return response({ size: failure === 'changed' ? 3 : upload.size, offset: 0 })
        if (command.op === 'write') return response({ offset: failure === 'offset' ? 0 : upload.size })
        return response({ size: upload.size, digest: 'bad' })
      })
      await expect(transferFile(link, task(), signal)).rejects.toThrow(failure)
      expect(calls.at(-1)).toBe('cancel')
    }
  })
})

describe('explicit clipboard', () => {
  it('enforces separate consent and limits before requesting any bytes', async () => {
    const request = vi.fn()
    const denied = clipboard(peer(request), signal)
    await expect(denied.receiveText()).rejects.toThrow('denied')
    const only = clipboard(peer(request, { clipboard: true }), signal)
    await expect(only.files()).rejects.toThrow('denied')
    await expect(only.copyFile(['x'], 'a')).rejects.toThrow('denied')
    await expect(only.sendText('кириллица'.repeat(5000))).rejects.toThrow('invalid_text')
    await expect(only.sendText('')).rejects.toThrow('clipboard_limit')
    await expect(checkedImage(new Blob(['bad']))).rejects.toThrow('unsupported')
    await expect(checkedImage(new Blob([new Uint8Array(imageLimit + 1)]))).rejects.toThrow('clipboard_limit')
    expect(request).not.toHaveBeenCalled()
  })
  it('rejects unsafe file metadata and oversized remote clipboard payloads', async () => {
    const calls: string[] = []
    const link = peer(async cmd => {
      if (cmd.op !== 'clipboard') throw Error('unexpected')
      calls.push(cmd.request.action)
      return response({ files: [{ path: ['..'], size: 1, version: 'a0' }], size: imageLimit + 1 })
    }, { list: true, read: true, clipboard: true })
    const remote = clipboard(link, signal)
    await expect(remote.files()).rejects.toThrow('invalid_reply')
    await expect(remote.receiveImage()).rejects.toThrow('invalid_reply')
    expect(calls).toEqual(['files', 'receive', 'cancel'])
    expect(dataMessage(Error('private user data'))).not.toContain('private user data')
  })
})
