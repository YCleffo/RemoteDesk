import { ref, shallowReactive } from 'vue'
import { fileLimit, listFiles, memoryLimit, validPath, type DataPeer, type RemoteEntry } from './desktop-data'
import { chooseDestination, downloadBlob, saveBlob } from './save'
import { folderArchive, transferFile } from './file-transfer'

const messages: Record<string, string> = {
  denied: 'У сеанса нет этого разрешения.', ended: 'Сеанс завершён.', interrupted: 'Связь прервана. Повторите после восстановления.',
  invalid_name: 'Проверьте имя, длину пути и вложенность папок.', unsafe_path: 'Ссылки и перенаправления недоступны.',
  not_found: 'Файл или папка больше не существует.', root_missing: 'Создайте папку RemoteDesk Share в профиле Windows или запросите запись.',
  access_denied: 'Windows не разрешила эту операцию.', disk_full: 'Недостаточно места на диске Windows.',
  conflict: 'Файл с таким именем уже есть.', changed: 'Файл изменился. Обновите список и выберите его заново.',
  busy: 'Файл или канал занят. Повторите позже.', timeout: 'Истекло время ожидания ответа Windows.',
  transfer_missing: 'Временные данные уже удалены. Повторите передачу.', offset: 'Смещение не совпало. Повторите передачу.',
  integrity: 'Контрольные суммы не совпали. Файл не сохранён.', size_limit: 'Максимальный размер файла — 1 ГиБ.',
  archive_limit: 'Для ZIP выберите папку до 128 МиБ.', picker_required: 'Для файлов больше 128 МиБ нужен браузер с выбором места сохранения.',
  directory_limit: 'Слишком много элементов или уровней вложенности.', queue_limit: 'В очереди может быть до 128 элементов. Уберите завершённые.',
  quota: 'Достигнут лимит сеанса.', io_error: 'Не удалось прочитать или записать файл.',
  backup_retained: 'При замене возник конфликт. Исходный файл сохранён на ПК с префиксом .remotedesk-backup-.',
  saved_with_backup: 'Файл записан. На ПК осталась резервная копия с префиксом .remotedesk-backup-.',
  invalid_reply: 'Неверный ответ агента.', chunk_size: 'Неверный размер блока.', unsupported: 'Этот формат недоступен.',
  invalid_text: 'Введите корректный текст до 64 КиБ в UTF-8 без нулевого символа.',
  picker_denied: 'Нет разрешения на сохранение. Выберите доступную папку или откройте сайт в браузере.',
  native_save_unavailable: 'В этом WebView2 нет выбора места сохранения. Откройте сайт в браузере.',
  paste_manually: 'Браузер не разрешил чтение. Вставьте текст вручную в поле.',
  copy_manually: 'Браузер не разрешил копирование. Скопируйте выделенный текст вручную.',
  save_manually: 'Браузер не разрешил копирование. Сохраните PNG на это устройство.',
  clipboard_busy: 'Буфер обмена Windows занят. Повторите попытку.', clipboard_limit: 'Содержимое буфера слишком велико.',
}
export function dataMessage(error: unknown) {
  return (error instanceof Error && messages[error.message]) || 'Операция не выполнена. Проверьте соединение и доступ к файлу.'
}
export const states = {
  waiting: 'В очереди', running: 'Передача', paused: 'Восстановление связи', verified: 'Проверено',
  conflict: 'Совпадение имён', skipped: 'Пропущено', failed: 'Ошибка', cancelled: 'Отменено',
}
export type Job = {
  id: string; path: string[]; upload?: File; download?: RemoteEntry; folder?: boolean
  state: keyof typeof states; bytes: number; total: number; message: string; replacement?: string
  conflict?: RemoteEntry; url?: string; destination?: FileSystemFileHandle; urlBytes?: number
}
type Item = Pick<Job, 'path' | 'upload' | 'download' | 'folder' | 'destination'>
export type FileQueue = ReturnType<typeof fileQueue>
export type SelectedFile = { path: string[]; file?: File }

export async function droppedFiles(transfer: DataTransfer) {
  const selected: SelectedFile[] = []
  const visit = async (entry: FileSystemEntry, parent: string[]) => {
    if (selected.length >= 128) throw Error('queue_limit')
    const path = [...parent, entry.name]
    if (!validPath(path)) throw Error('invalid_name')
    if (entry.isFile) {
      const file = await new Promise<File>((yes, no) => (entry as FileSystemFileEntry).file(yes, no))
      selected.push({ path, file })
    } else if (entry.isDirectory) {
      selected.push({ path })
      const reader = (entry as FileSystemDirectoryEntry).createReader()
      for (;;) {
        const batch = await new Promise<FileSystemEntry[]>((yes, no) => reader.readEntries(yes, no))
        if (!batch.length) break
        for (const child of batch) await visit(child, path)
      }
    }
  }
  const entries = Array.from(transfer.items, item => item.webkitGetAsEntry?.()).filter(e => !!e)
  if (entries.length) for (const entry of entries) await visit(entry, [])
  else for (const file of transfer.files) selected.push({ path: [file.name], file })
  return selected
}

export function fileQueue(peer: DataPeer) {
  const jobs = shallowReactive<Job[]>([])
  const revision = ref(0)
  let active: { job: Job; stop: AbortController } | undefined
  let closed = false

  function release(job: Job) {
    if (job.url) URL.revokeObjectURL(job.url)
    job.url = undefined; job.urlBytes = 0
  }

  function save(job: Job, blob: Blob) {
    let held = jobs.reduce((n, item) => n + (item.urlBytes ?? 0), 0)
    for (const item of jobs) {
      if (held + blob.size <= memoryLimit) break
      held -= item.urlBytes ?? 0
      release(item)
    }
    job.url = downloadBlob(blob, job.download!.name + (job.download!.folder ? '.zip' : ''))
    job.urlBytes = blob.size
  }

  async function run(job: Job, signal: AbortSignal) {
    const path = job.path
    await peer.wait(signal)
    signal.throwIfAborted()
    job.state = 'running'
    const progress = (count: number) => { job.bytes = count }
    const paused = (value: boolean) => { job.state = value ? 'paused' : 'running' }
    const refresh = () => { revision.value++ }
    if (job.folder) {
      await peer.request({ op: 'mkdir', path }, signal)
      refresh()
      job.message = 'Папка готова'
    } else if (job.upload) {
      await transferFile(peer, { path, upload: job.upload, replace: job.replacement, progress, paused }, signal)
      refresh()
      job.message = 'Сохранено на ПК · SHA-256 совпадает'
    } else if (job.download) {
      const entry = job.download
      if (entry.folder) {
        const zip = await folderArchive(peer, path, signal, (count, total) => { job.total = total; progress(count) }, paused)
        signal.throwIfAborted()
        if (job.destination) await saveBlob(job.destination, zip, () => !signal.aborted)
        else save(job, zip)
      } else {
        const chunks: BlobPart[] = []
        const writer = await job.destination?.createWritable()
        try {
          if (!writer && entry.size > memoryLimit) throw Error('picker_required')
          await transferFile(peer, { path, entry, progress, paused, sink: async bytes => {
            if (writer) await writer.write(bytes)
            else chunks.push(bytes)
          } }, signal)
          signal.throwIfAborted()
          if (writer) await writer.close()
          else save(job, new Blob(chunks, { type: 'application/octet-stream' }))
        } catch (error) {
          await writer?.abort().catch(() => undefined)
          throw error
        }
      }
      job.message = (job.destination ? 'Сохранено' : 'Передано браузеру') + ' · SHA-256 совпадает'
    }
  }

  async function pump() {
    if (active || closed) return
    const job = jobs.find(item => item.state === 'waiting')
    if (!job) return
    const stop = new AbortController()
    active = { job, stop }
    job.state = 'paused'; job.bytes = 0; job.message = ''
    try {
      await run(job, stop.signal)
      job.state = 'verified'
      job.upload = undefined
      job.destination = undefined
    } catch (error) {
      if (error instanceof Error && error.message === 'conflict' && job.upload && !stop.signal.aborted) {
        job.state = 'conflict'
        try {
          const list = await listFiles(peer, job.path.slice(0, -1), stop.signal)
          job.conflict = list.find(e => !e.folder && e.name.toLowerCase() === job.path.at(-1)?.toLowerCase())
        } catch { /* rename and skip remain available */ }
      } else if (stop.signal.aborted) job.state = 'cancelled'
      else { job.state = 'failed'; job.message = dataMessage(error) }
    } finally {
      active = undefined
      void pump()
    }
  }

  function enqueue(items: Item[]) {
    if (closed) throw Error('ended')
    if (items.length + jobs.length > 128) throw Error('queue_limit')
    for (const { path, upload, download } of items) {
      if (!validPath(path)) throw Error('invalid_name')
      if ((upload?.size ?? download?.size ?? 0) > fileLimit) throw Error('size_limit')
    }
    for (const item of items) {
      jobs.push(shallowReactive<Job>({ id: crypto.randomUUID(), ...item, state: 'waiting', message: '', bytes: 0,
        total: item.upload?.size ?? item.download?.size ?? 0 }))
    }
    void pump()
  }

  function upload(parent: string[], selection: SelectedFile[]) {
    if (!peer.rights.write) throw Error('denied')
    const items: Item[] = []
    const folders = new Set<string>()
    for (const { path, file } of selection) {
      const depth = path.length - (file ? 1 : 0)
      if (depth && !peer.rights.folders) throw Error('denied')
      if (depth) {
        const dir = path.slice(0, depth)
        const key = JSON.stringify(dir)
        if (!folders.has(key)) { folders.add(key); items.push({ path: [...parent, ...dir], folder: true }) }
      }
      if (file) items.push({ path: [...parent, ...path], upload: file })
    }
    enqueue(items)
  }
  async function download(parent: string[], entry: RemoteEntry) {
    if (!peer.rights.read) throw Error('denied')
    if (closed) throw Error('ended')
    if (!entry.folder && entry.size > fileLimit) throw Error('size_limit')
    const path = [...parent, entry.name]
    if (!validPath(path)) throw Error('invalid_name')
    const destination = await chooseDestination(entry.name + (entry.folder ? '.zip' : ''), entry.size)
    enqueue([{ path, download: entry, destination }])
  }
  function cancel(job: Job) {
    if (active?.job === job) active.stop.abort()
    else if (job.state === 'waiting') job.state = 'cancelled'
  }
  function retry(job: Job, choice: 'retry' | 'skip' | 'rename' | 'replace', name?: string) {
    if (!['failed', 'cancelled', 'conflict'].includes(job.state) || closed) return
    if (choice === 'skip') { job.state = 'skipped'; job.upload = undefined; return }
    job.replacement = undefined
    if (choice === 'replace') {
      if (!peer.rights.replace || !job.conflict) throw Error('denied')
      job.replacement = job.conflict.version
    } else if (choice === 'rename') {
      const path = [...job.path.slice(0, -1), name ?? '']
      if (!validPath(path)) throw Error('invalid_name')
      job.path = path
    }
    job.conflict = undefined; job.state = 'waiting'; job.message = ''
    void pump()
  }
  function clear() {
    for (const item of [...jobs]) {
      if (['verified', 'cancelled', 'skipped', 'failed'].includes(item.state)) {
        release(item); jobs.splice(jobs.indexOf(item), 1)
      }
    }
  }
  function close() {
    closed = true
    active?.stop.abort()
    jobs.splice(0).forEach(release)
  }
  return { jobs, upload, download, retry, cancel, clear, close, revision }
}
