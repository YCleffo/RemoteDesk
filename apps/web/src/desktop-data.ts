import { abortableDelay } from './abortable-delay'

export const rights = ['list', 'read', 'write', 'folders', 'replace', 'clipboard'] as const
export type Right = typeof rights[number]
export type DataRights = Partial<Record<Right, boolean>>
export const rightNames: Record<Right, string> = {
  list: 'Список файлов и папок', read: 'Скачивание с ПК', write: 'Загрузка на ПК',
  folders: 'Создание папок', replace: 'Замена файлов', clipboard: 'Буфер обмена в обе стороны',
}
export const chunkSize = 12 * 1024
export const fileLimit = 1024 ** 3
export const memoryLimit = 128 * 1024 ** 2
// Includes the disconnect grace period and one ICE negotiation. Closing
// the session still terminates the wait as soon as the grant is lost.
export const recoveryWaitMs = 15_000
const packetLimit = 16 * 1024

export function validRights(scope: string, data: DataRights) {
  return Object.keys(data).every(name => rights.includes(name as Right) && typeof data[name as Right] === 'boolean') &&
    (!rights.some(key => data[key]) || (scope === 'control' &&
      (!(data.read || data.write) || !!data.list) && (!(data.folders || data.replace) || !!data.write)))
}
export function sameRights(a: DataRights, b: DataRights = {}) {
  return validRights('control', b) && rights.every(key => !!a[key] === !!b[key])
}
export type RemoteEntry = { name: string; size: number; folder: boolean; modified: number; version: string }
export type ClipFormat = 'text' | 'png'
export type ClipRequest =
  | { action: 'send'; format: ClipFormat; size: number }
  | { action: 'receive'; format: ClipFormat }
  | { action: 'chunk'; offset: number }
  | { action: 'finish'; digest: string }
  | { action: 'cancel' | 'files' }
  | { action: 'copyFile'; path: string[]; version: string }
type Command =
  | { op: 'clipboard'; request: ClipRequest }
  | { op: 'list'; path: string[]; offset: number }
  | { op: 'mkdir'; path: string[] }
  | { op: 'upload'; transfer: string; path: string[]; size: number; source: string; replace?: string }
  | { op: 'download'; transfer: string; path: string[]; source: string }
  | { op: 'write' | 'read'; transfer: string; offset: number }
  | { op: 'resume'; transfer: string; source: string; offset: number; digest: string }
  | { op: 'finish'; transfer: string; digest: string }
  | { op: 'cancel'; transfer: string }

export type Reply = { meta: Record<string, unknown>; bytes: Uint8Array<ArrayBuffer> }
type Pending = { resolve: (value: Reply) => void; reject: (error: Error) => void }
export interface DataPeer {
  readonly rights: DataRights
  request(command: Command, signal: AbortSignal, bytes?: Uint8Array): Promise<Reply>
  wait(signal: AbortSignal): Promise<void>
}

export class DataLink implements DataPeer {
  private sequence = 0
  private outbound = Promise.resolve()
  private readonly pending = new Map<number, Pending>()
  private active = false
  private disposed = false
  private readonly encoder = new TextEncoder()
  private readonly decoder = new TextDecoder('utf-8', { fatal: true })

  constructor(private readonly channel: RTCDataChannel, readonly rights: DataRights,
    private readonly allowed: () => boolean, private readonly terminate: () => void) {
    channel.binaryType = 'arraybuffer'
    channel.onmessage = ({ data }) => this.receive(data)
    channel.onclose = () => { if (!this.disposed) this.terminate() }
    channel.onerror = channel.onclose
  }

  private receive(data: unknown) {
    try {
      if (!(data instanceof ArrayBuffer) || data.byteLength > packetLimit) throw Error('invalid_reply')
      const packet = new Uint8Array(data)
      const split = packet.indexOf(10)
      if (split < 0) throw Error('invalid_reply')
      const response = JSON.parse(this.decoder.decode(packet.subarray(0, split)))
      const pending = this.pending.get(response.id)
      if (!pending) return
      if (!this.allowed() || !this.active) pending.reject(Error('interrupted'))
      else if (typeof response.error === 'string') pending.reject(Error(response.error))
      else if (response.ok && typeof response.ok === 'object') pending.resolve({ meta: response.ok, bytes: packet.subarray(split + 1) })
      else throw Error('invalid_reply')
    } catch { this.terminate() }
  }

  setActive(active: boolean) {
    this.active = active
    if (!active) this.pending.forEach(request => request.reject(Error('interrupted')))
  }

  close() {
    this.disposed = true
    this.active = false
    this.pending.forEach(request => request.reject(Error('ended')))
    this.channel.close()
  }

  async wait(signal: AbortSignal) {
    const deadline = performance.now() + recoveryWaitMs
    while (!this.disposed && (!this.active || !this.allowed() || this.channel.readyState !== 'open')) {
      if (performance.now() >= deadline) throw Error('timeout')
      await abortableDelay(80, signal)
    }
    signal.throwIfAborted()
    if (this.disposed) throw Error('ended')
  }

  async request(command: Command, signal: AbortSignal, bytes = new Uint8Array(0) as Uint8Array) {
    signal.throwIfAborted()
    if (this.disposed) throw Error('ended')
    if (!this.active || !this.allowed() || this.channel.readyState !== 'open') throw Error('interrupted')
    if (this.pending.size >= 8) throw Error('busy')
    const id = ++this.sequence
    const header = this.encoder.encode(JSON.stringify({ id, command }) + '\n')
    if (header.length > 4097 || bytes.length > chunkSize || header.length + bytes.length > packetLimit) throw Error('size_limit')
    const packet = new Uint8Array(header.length + bytes.length)
    packet.set(header); packet.set(bytes, header.length)
    return new Promise<Reply>((resolve, reject) => {
      const abort = () => fail(signal.reason)
      const timer = setTimeout(() => fail(Error('timeout')), 8000)
      const clear = () => {
        this.pending.delete(id)
        clearTimeout(timer)
        signal.removeEventListener('abort', abort)
      }
      const fail = (reason: Error) => { clear(); reject(reason) }
      this.pending.set(id, { resolve: value => { clear(); resolve(value) }, reject: fail })
      signal.addEventListener('abort', abort, { once: true })
      // Reserve a slot before waiting. A short final chunk must never
      // overtake earlier full chunks while SCTP is draining.
      this.outbound = this.outbound.then(async () => {
        const start = performance.now()
        while (this.pending.has(id) && this.channel.bufferedAmount + packet.length > 4 * packetLimit) {
          if (performance.now() - start > 3000) throw Error('timeout')
          await abortableDelay(8, signal)
        }
        if (!this.pending.has(id)) return
        if (this.disposed || !this.active || !this.allowed()) throw Error('interrupted')
        try { this.channel.send(packet) } catch { throw Error('interrupted') }
      }).catch(fail)
    })
  }
}

export function validComponent(value: string) {
  return value.length > 0 && value.length <= 180 && !/[<>:"/\\|?*\p{Cc}\p{Cs}\u202a-\u202e\u2066-\u2069]|[. ]$/u.test(value) &&
    !/^\.remotedesk-/i.test(value) && !/^(con|prn|aux|nul|clock\$|conin\$|conout\$|(?:com|lpt)[0-9¹²³]) *(?:\.|$)/i.test(value)
}

export function validPath(path: string[]) {
  return path.length > 0 && path.length <= 16 && path.every(name => typeof name === 'string' && validComponent(name)) &&
    new TextEncoder().encode(path.join('')).length <= 1024
}

export async function listFiles(peer: DataPeer, path: string[], signal: AbortSignal) {
  if (!peer.rights.list) throw Error('denied')
  if (path.length && !validPath(path)) throw Error('invalid_name')
  const entries: RemoteEntry[] = []
  let next: unknown = 0
  do {
    const { meta } = await peer.request({ op: 'list', path, offset: entries.length }, signal)
    if (!Array.isArray(meta.entries) || meta.entries.length > 48) throw Error('invalid_reply')
    for (const item of meta.entries) {
      if (typeof item?.name !== 'string' || !validComponent(item.name) || typeof item.folder !== 'boolean' ||
        !Number.isSafeInteger(item.modified) || !Number.isSafeInteger(item.size) || item.size < 0 ||
        typeof item.version !== 'string' || !/^[a-f\d-]{1,128}$/i.test(item.version)) throw Error('invalid_reply')
      entries.push(item)
    }
    next = meta.next
    if (entries.length > 4096 || (next !== null && (!meta.entries.length || next !== entries.length))) throw Error('directory_limit')
  } while (next !== null)
  return entries
}
