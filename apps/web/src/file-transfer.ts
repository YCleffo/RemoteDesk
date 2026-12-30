import { sha256 } from '@noble/hashes/sha2.js'
import { bytesToHex } from '@noble/hashes/utils.js'
import { abortableDelay } from './abortable-delay'
import { chunkSize, fileLimit, listFiles, memoryLimit, validComponent, type DataPeer, type RemoteEntry } from './desktop-data'

export type Transfer = { path: string[]; progress: (count: number) => void; paused: (value: boolean) => void } & (
  | { upload: File; replace?: string }
  | { entry: RemoteEntry; sink: (chunk: Uint8Array<ArrayBuffer>) => Promise<void> }
)
function interrupted(error: unknown) {
  return error instanceof Error && ['timeout', 'interrupted', 'resume_required'].includes(error.message)
}

export async function transferFile(peer: DataPeer, task: Transfer, signal: AbortSignal) {
  const { path } = task
  if (!path.length || path.length > 16 || !path.every(validComponent)) throw Error('invalid_name')
  const sending = 'upload' in task
  if (!peer.rights.list || (sending ? !peer.rights.write || (!!task.replace && !peer.rights.replace) : !peer.rights.read)) throw Error('denied')
  const size = sending ? task.upload.size : task.entry.size
  if (size > fileLimit) throw Error('size_limit')
  const transfer = crypto.randomUUID()
  const source = sending ? size + '-' + task.upload.lastModified + '-' + transfer : task.entry.version
  const hash = sha256.create()
  const digest = () => bytesToHex(hash.clone().digest())
  let offset = 0
  let complete = false
  let attempts = 0
  const resume = async () => {
    task.paused(true)
    for (;;) {
      signal.throwIfAborted()
      if (++attempts > 3) throw Error('timeout')
      try {
        await peer.wait(signal)
        await abortableDelay(120, signal)
        const { meta } = await peer.request({ op: 'resume', transfer, source, offset, digest: digest() }, signal)
        if (meta.offset !== offset) throw Error('offset')
        task.paused(false)
        return
      } catch (error) { if (!interrupted(error)) throw error }
    }
  }
  try {
    await peer.wait(signal)
    for (;;) {
      try {
        const { meta } = await peer.request(sending
          ? { op: 'upload', path, transfer, source, size, replace: task.replace }
          : { op: 'download', path, transfer, source }, signal)
        if (meta.size !== size || meta.offset !== 0) throw Error('changed')
        task.paused(false)
        break
      } catch (error) {
        if (!interrupted(error)) throw error
        try {
          await resume()
          break
        } catch (failure) {
          // No bytes have been acknowledged. Only restart if the host
          // explicitly confirms that this transfer has never been opened.
          if (!(failure instanceof Error && failure.message === 'transfer_missing' && attempts < 3)) throw failure
        }
      }
    }
    while (offset < size) {
      signal.throwIfAborted()
      // One ordered window, at most 48 KiB of file payload in flight. Resolve
      // every pending promise before retrying a prefix after a link interruption.
      const start = offset
      const end = Math.min(size, start + 4 * chunkSize)
      const window = sending ? new Uint8Array(await task.upload.slice(start, end).arrayBuffer()) : null
      if (window && window.byteLength !== end - start) throw Error('changed')
      const requests = []
      for (let at = start; at < end; at += chunkSize) {
        requests.push(peer.request({ op: sending ? 'write' : 'read', transfer, offset: at }, signal,
          window?.subarray(at - start, at - start + chunkSize)))
      }
      const replies = await Promise.allSettled(requests)
      try {
        for (const result of replies) {
          signal.throwIfAborted()
          if (result.status === 'rejected') throw result.reason
          const next = Math.min(offset + chunkSize, size)
          if (result.value.meta.offset !== next) throw Error('offset')
          const bytes = window?.subarray(offset - start, next - start) ?? result.value.bytes
          if (bytes.length !== next - offset) throw Error('chunk_size')
          hash.update(bytes)
          if (!sending) await task.sink(bytes)
          offset = next
          task.progress(offset)
        }
      } catch (error) {
        if (!interrupted(error)) throw error
        await resume()
      }
    }
    signal.throwIfAborted()
    const expected = digest()
    for (;;) {
      try {
        const finished = await peer.request({ op: 'finish', transfer, digest: expected }, signal)
        if (finished.meta.size !== size || finished.meta.digest !== expected) throw Error('integrity')
        complete = true
        return expected
      } catch (error) {
        if (!interrupted(error)) throw error
        await resume()
      }
    }
  } finally {
    hash.destroy()
    if (!complete) {
      const cleanup = AbortSignal.timeout(6500)
      try {
        await peer.wait(cleanup)
        await peer.request({ op: 'cancel', transfer }, cleanup)
      } catch { /* the host also drops its temporary on lease or inactivity expiry */ }
    }
  }
}

export async function folderArchive(peer: DataPeer, path: string[], signal: AbortSignal,
  progress: (count: number, total: number) => void, paused: (value: boolean) => void) {
  if (!peer.rights.read || !peer.rights.list) throw Error('denied')
  const tree: { path: string[]; entry?: RemoteEntry }[] = []
  let total = 0
  const walk = async (parent: string[]) => {
    if (parent.length > 16 || tree.length >= 512) throw Error('directory_limit')
    tree.push({ path: parent })
    for (const entry of await listFiles(peer, parent, signal)) {
      if (tree.length >= 512) throw Error('directory_limit')
      const child = [...parent, entry.name]
      if (entry.folder) await walk(child)
      else {
        total += entry.size
        if (total > memoryLimit) throw Error('archive_limit')
        tree.push({ path: child, entry })
      }
    }
  }
  await walk(path)
  progress(0, total)
  const { Zip, ZipPassThrough } = await import('fflate')
  const parts: BlobPart[] = []
  let count = 0
  const zip = new Zip((error, data) => {
    if (error) throw error
    parts.push(new Uint8Array(data))
  })
  try {
    for (const item of tree) {
      signal.throwIfAborted()
      const relative = item.path.slice(path.length - 1).join('/')
      const output = new ZipPassThrough(relative + (item.entry ? '' : '/'))
      zip.add(output)
      if (item.entry) {
        await transferFile(peer, {
          path: item.path, entry: item.entry, paused,
          progress: n => progress(count + n, total),
          sink: async bytes => { output.push(bytes) },
        }, signal)
        count += item.entry.size
      }
      output.push(new Uint8Array(), true)
    }
    zip.end()
    return new Blob(parts, { type: 'application/zip' })
  } finally { zip.terminate() }
}
