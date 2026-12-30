import { isNativeShell } from './client-mode'
import { memoryLimit } from './desktop-data'

type Picker = (options: { suggestedName: string }) => Promise<FileSystemFileHandle>

// The shell blocks ordinary WebView downloads. Both clients use the browser's
// own picker on a user gesture, with no native bridge or ambient disk access.
export async function chooseDestination(suggestedName: string, size = 0) {
  const shell = isNativeShell(window.location.search)
  if (!shell && size <= memoryLimit) return
  const picker = (window as Window & { showSaveFilePicker?: Picker }).showSaveFilePicker
  if (!picker) throw Error(shell ? 'native_save_unavailable' : 'picker_required')
  try { return await picker.call(window, { suggestedName }) }
  catch (error) {
    if (error instanceof DOMException && error.name === 'AbortError') throw error
    throw Error('picker_denied')
  }
}

export function downloadBlob(blob: Blob, name: string) {
  const link = document.createElement('a')
  const url = URL.createObjectURL(blob)
  link.download = name
  link.href = url
  try { link.click() }
  catch (error) { URL.revokeObjectURL(url); throw error }
  return url
}

export async function saveBlob(handle: FileSystemFileHandle, blob: Blob, allowed: () => boolean) {
  if (!allowed()) throw Error('ended')
  const writer = await handle.createWritable()
  try {
    if (!allowed()) throw Error('ended')
    await writer.write(blob)
    if (!allowed()) throw Error('ended')
    await writer.close()
  } catch (error) {
    await writer.abort().catch(() => undefined)
    throw error
  }
}

export async function saveImage(source: Blob | Promise<Blob>, name: string, allowed: () => boolean) {
  const [handle, image] = await Promise.all([chooseDestination(name), source])
  if (!allowed()) throw Error('ended')
  if (handle) await saveBlob(handle, image, allowed)
  else {
    const url = downloadBlob(image, name)
    window.setTimeout(() => URL.revokeObjectURL(url), 1000)
  }
}
