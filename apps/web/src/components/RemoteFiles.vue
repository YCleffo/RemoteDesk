<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { listFiles, type DataPeer, type RemoteEntry } from '../desktop-data'
import { dataMessage, droppedFiles, states, type FileQueue, type Job } from '../file-queue'
import { clipboard } from '../clipboard'
import SolarIcon from './SolarIcon.vue'
import IconButton from './IconButton.vue'

const props = defineProps<{ peer: DataPeer; queue: FileQueue; active: boolean; startTransfers?: boolean }>()
const path = defineModel<string[]>({ required: true })
const entries = ref<RemoteEntry[]>([])
const picker = ref<HTMLInputElement>()
const folderPicker = ref<HTMLInputElement>()
const folderSupported = 'webkitdirectory' in document.createElement('input')
const loading = ref(false)
const search = ref('')
const shown = ref(48)
const filtered = computed(() => {
  const term = search.value.trim().toLowerCase()
  return term ? entries.value.filter(entry => entry.name.toLowerCase().includes(term)) : entries.value
})
watch(search, () => { shown.value = 48 })
const error = ref('')
const listingError = ref('')
const folderName = ref('')
const newName = reactive<Record<string, string>>({})
const drop = ref(false)
const copied = ref('')
const copy = new AbortController()
async function copyFile(entry: RemoteEntry) {
  copied.value = ''
  const destination = [...path.value, entry.name]
  await clipboard(props.peer, copy.signal).copyFile(destination, entry.version)
  copied.value = destination.join(' / ') + ' · Скопировано в буфер Windows'
}
let listing: AbortController | undefined
let disposed = false
const canUpload = computed(() => !transfers.value && props.active && props.peer.rights.write && !loading.value && !listingError.value)
const formatter = new Intl.NumberFormat('ru-RU')
const bytes = (value: number) => formatter.format(value) + ' Б'
const date = (value: number) => new Date(value).toLocaleString('ru-RU', { dateStyle: 'short', timeStyle: 'short' })
const busy = (job: Job) => ['waiting', 'running', 'paused'].includes(job.state)
const unfinished = (job: Job) => busy(job) || job.state === 'conflict'
const transfers = ref(!!props.startTransfers || props.queue.jobs.some(unfinished))
const summary = computed(() => props.queue.jobs.find(job => job.state === 'running' || job.state === 'paused') ??
  props.queue.jobs.find(job => job.state === 'conflict' || job.state === 'failed'))
const ordered = computed(() => {
  // Keep the current job and any decisions in reach, even after a large folder.
  const rank = (job: Job) => job.state === 'conflict' ? 1 : job.state === 'waiting' ? 2 : busy(job) ? 0 : 3
  return [...props.queue.jobs].reverse().sort((a, b) => rank(a) - rank(b))
})
const tabs = ref<HTMLElement>()
function selectTab(next: boolean) {
  transfers.value = next
  drop.value = false
  error.value = copied.value = ''
  void nextTick(() => {
    const panel = tabs.value?.closest('dialog')
    if (panel) panel.scrollTop = 0
    tabs.value?.querySelector<HTMLButtonElement>('[aria-pressed=true]')?.focus({ preventScroll: true })
  })
}
watch(() => props.queue.jobs.length, (count, before) => {
  if (!count && transfers.value) selectTab(false)
  else if (count > before && props.queue.jobs.slice(before).some(job => !job.folder)) selectTab(true)
})
async function refresh() {
  listing?.abort()
  if (!props.active || disposed || transfers.value) { loading.value = false; return }
  const request = new AbortController()
  listing = request
  loading.value = true; listingError.value = ''
  try {
    const list = await listFiles(props.peer, path.value, request.signal)
    if (!request.signal.aborted) {
      entries.value = list
      if (list.length <= 48) search.value = ''
    }
  } catch (e) {
    if (!request.signal.aborted) { entries.value = []; listingError.value = dataMessage(e) }
  } finally { if (request === listing) loading.value = false }
}
function navigate(next: string[]) {
  path.value = next; entries.value = []; search.value = ''; shown.value = 48
  error.value = ''; folderName.value = ''; copied.value = ''
}
watch([path, transfers, () => props.active, () => props.queue.revision.value], refresh, { immediate: true })
onBeforeUnmount(() => { disposed = true; listing?.abort(); copy.abort() })
function attempt(action: () => void | Promise<void>) {
  error.value = ''
  try {
    const result = action()
    result?.catch(e => { if (!disposed && e?.name !== 'AbortError') error.value = dataMessage(e) })
  } catch (e) { error.value = dataMessage(e) }
}
function pick(event: Event) {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  input.value = ''
  if (canUpload.value) attempt(() => props.queue.upload(path.value,
    files.map(file => ({ path: (file.webkitRelativePath || file.name).split('/'), file }))))
}
function handleDrop(event: DragEvent) {
  drop.value = false
  const transfer = event.dataTransfer, target = path.value
  if (!transfer || !canUpload.value) return
  attempt(async () => {
    const items = await droppedFiles(transfer)
    if (!disposed && canUpload.value) props.queue.upload(target, items)
  })
}
function mkdir() {
  attempt(() => props.queue.upload(path.value, [{ path: [folderName.value] }]))
  if (!error.value) folderName.value = ''
}
</script>

<template>
  <div class="file-panel" :class="{ 'drop-target': drop }" @dragover.prevent="drop = !!canUpload" @dragleave="drop = false" @drop.prevent="handleDrop">
    <div v-if="peer.rights.read || peer.rights.write" ref="tabs" class="file-tabs" role="group" aria-label="Раздел файлов">
      <button type="button" data-files="browse" :aria-pressed="!transfers" @click="selectTab(false)">На ПК</button>
      <button type="button" data-files="transfers" :aria-pressed="transfers" @click="selectTab(true)">Передачи · {{ queue.jobs.length }}</button>
    </div>
    <p v-if="!active" role="status" class="notice">Связь прервана. Ожидаем восстановления доступа…</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <template v-if="!transfers">
      <p v-if="summary" role="status" class="small-note" :class="{ error: summary.state === 'failed' }">
        {{ summary.message || states[summary.state] }} · {{ summary.path.at(-1) }}
        <template v-if="busy(summary) && !summary.folder"> · {{ bytes(summary.bytes) }} из {{ bytes(summary.total) }}</template>
      </p>
      <div class="toolbar file-location">
        <nav aria-label="Путь на Windows" class="breadcrumbs">
          <button type="button" :disabled="!path.length" @click="navigate([])">RemoteDesk Share</button>
          <template v-for="(part, index) in path" :key="index">
            <span aria-hidden="true">/</span>
            <button type="button" :disabled="index === path.length - 1" @click="navigate(path.slice(0, index + 1))">{{ part }}</button>
          </template>
        </nav>
        <IconButton icon="refresh" label="Обновить папку" :disabled="loading || !active" @click="refresh" />
      </div>
      <p v-if="!peer.rights.read || !peer.rights.write" class="small-note">
        {{ peer.rights.read ? 'Разрешено только скачивание.' : peer.rights.write ? 'Скачивание не разрешено.' : 'Разрешён только просмотр списка.' }}
      </p>
      <div v-if="peer.rights.write" class="file-actions">
        <div class="actions">
          <input ref="picker" type="file" multiple hidden @change="pick">
          <button type="button" class="primary" :disabled="!canUpload" @click="picker?.click()"><SolarIcon name="add" />Загрузить</button>
          <template v-if="peer.rights.folders && folderSupported">
            <input ref="folderPicker" type="file" webkitdirectory multiple hidden @change="pick">
            <button type="button" :disabled="!canUpload" @click="folderPicker?.click()">Загрузить папку</button>
          </template>
        </div>
        <p class="small-note">До 1 ГиБ на файл. Можно перетащить файлы в панель.</p>
        <form v-if="peer.rights.folders" class="file-form" @submit.prevent="mkdir">
          <input v-model="folderName" aria-label="Название новой папки" placeholder="Название папки" maxlength="180" autocomplete="off">
          <button type="submit" :disabled="!canUpload || !folderName" aria-label="Создать папку">Создать</button>
        </form>
      </div>
      <p v-if="listingError" class="error" role="alert">{{ listingError }}</p>
      <p v-if="copied" role="status">{{ copied }}</p>
      <p v-if="loading" role="status">Загрузка списка…</p>
      <p v-else-if="!listingError && !entries.length && active" role="status">В этой папке пока ничего нет.</p>
      <input v-if="entries.length > 48" v-model="search" type="search" placeholder="Найти в папке" aria-label="Найти в папке">
      <p v-if="search && !filtered.length" role="status">Совпадений нет.</p>
      <ul v-if="filtered.length" class="file-list" aria-label="Содержимое папки">
        <li v-for="entry in filtered.slice(0, shown)" :key="entry.name" class="file-row">
          <div>
            <button v-if="entry.folder" type="button" class="folder-entry" :disabled="!active" @click="navigate([...path, entry.name])">
              <SolarIcon name="chevron" />{{ entry.name }}
            </button>
            <strong v-else>{{ entry.name }}</strong>
            <p class="small-note">{{ entry.folder ? 'Папка' : bytes(entry.size) }} · {{ date(entry.modified) }}</p>
          </div>
          <div v-if="peer.rights.read" class="actions">
            <IconButton v-if="peer.rights.clipboard && !entry.folder" icon="copy" :label="'Копировать в буфер Windows ' + entry.name"
              :disabled="!active || loading" @click="attempt(() => copyFile(entry))" />
            <IconButton icon="download" :label="(entry.folder ? 'Скачать ZIP ' : 'Скачать ') + entry.name"
              :disabled="!active || loading" @click="attempt(() => queue.download(path, entry))" />
          </div>
        </li>
      </ul>
      <button v-if="filtered.length > shown" type="button" @click="shown += 48">Показать ещё · {{ filtered.length - shown }}</button>
    </template>
    <p v-else-if="!queue.jobs.length" role="status">Здесь появятся загрузки и скачивания за этот сеанс.</p>
    <section v-else class="file-queue" aria-label="Очередь передач">
      <button v-if="queue.jobs.some(job => !unfinished(job))" type="button" @click="queue.clear()">Убрать завершённые</button>
      <article v-for="job in ordered" :key="job.id" class="transfer" :data-latest="job.id === queue.jobs.at(-1)?.id">
        <strong>{{ job.download ? 'На это устройство' : 'На ПК' }} · {{ job.path.join(' / ') }}</strong>
        <div class="toolbar">
          <span role="status" :class="{ error: job.state === 'failed' }">{{ job.message || states[job.state] }}</span>
          <button v-if="busy(job)" type="button" @click="queue.cancel(job)">Отменить</button>
          <button v-if="job.state === 'cancelled' || job.state === 'failed'" type="button" :disabled="!active" @click="queue.retry(job, 'retry')">Повторить</button>
          <a v-if="job.url" :href="job.url" :download="job.download!.name + (job.download!.folder ? '.zip' : '')">Сохранить ещё раз</a>
        </div>
        <template v-if="!job.folder">
          <progress :max="job.total || 1" :value="!job.total && job.state === 'verified' ? 1 : job.bytes" :aria-label="'Передано ' + job.path.at(-1)" />
          <p class="small-note">{{ bytes(job.bytes) }} из {{ bytes(job.total) }}</p>
        </template>
        <template v-if="job.state === 'conflict'">
          <form class="file-form" @submit.prevent="attempt(() => queue.retry(job, 'rename', newName[job.id]))">
            <input v-model="newName[job.id]" aria-label="Новое имя файла" placeholder="Новое имя" maxlength="180">
            <button type="submit" :disabled="!newName[job.id] || !active">Переименовать</button>
          </form>
          <div class="actions">
            <button type="button" @click="queue.retry(job, 'skip')">Пропустить</button>
            <button v-if="peer.rights.replace && job.conflict" type="button" class="end-session" :disabled="!active" @click="attempt(() => queue.retry(job, 'replace'))">Заменить на ПК</button>
          </div>
        </template>
      </article>
    </section>
  </div>
</template>
