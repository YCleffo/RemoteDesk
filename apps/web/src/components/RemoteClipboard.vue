<script setup lang="ts">
import { onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { checkedImage, clipboard, type CopiedFile } from '../clipboard'
import type { DataPeer } from '../desktop-data'
import { dataMessage, type FileQueue } from '../file-queue'
import { textBytes } from '../local-data'
import { saveImage } from '../save'
import SelectControl from './SelectControl.vue'
import SolarIcon from './SolarIcon.vue'

const props = defineProps<{ peer: DataPeer; queue?: FileQueue; active: boolean }>()
const emit = defineEmits<{ files: [] }>()
const mode = ref('text')
const text = ref('')
const editor = ref<HTMLTextAreaElement>()
const picker = ref<HTMLInputElement>()
const image = shallowRef<Blob>()
const url = ref('')
const selection = shallowRef<File[]>([])
const remoteFiles = ref<CopiedFile[]>([])
const canPaste = !!navigator.clipboard?.readText
const canCopy = !!navigator.clipboard?.writeText
const canCopyImage = !!navigator.clipboard?.write && typeof ClipboardItem === 'function' &&
  (ClipboardItem.supports?.('image/png') ?? true)
const pending = shallowRef<AbortController>()
const message = ref('')
const error = ref('')
let disposed = false

function setImage(blob?: Blob) {
  if (url.value) URL.revokeObjectURL(url.value)
  url.value = blob ? URL.createObjectURL(blob) : ''
  image.value = blob
}
function clear() {
  pending.value?.abort()
  setImage()
  text.value = ''; selection.value = []; remoteFiles.value = []
  message.value = ''; error.value = ''
}
watch(mode, clear)
watch(() => props.active, active => { if (!active) clear() })
onBeforeUnmount(() => { disposed = true; clear() })

async function run(action: (signal: AbortSignal) => Promise<string>) {
  if (pending.value || !props.active || disposed) return
  const request = new AbortController()
  pending.value = request
  message.value = ''; error.value = ''
  try {
    const result = await action(request.signal)
    if (!request.signal.aborted) message.value = result
  } catch (e) {
    if (!request.signal.aborted && !(e instanceof DOMException && e.name === 'AbortError')) error.value = dataMessage(e)
  } finally { pending.value = undefined }
}

async function receive(signal: AbortSignal) {
  const remote = clipboard(props.peer, signal)
  if (mode.value === 'text') {
    const value = await remote.receiveText()
    signal.throwIfAborted()
    text.value = value
  } else if (mode.value === 'png') {
    const value = await remote.receiveImage()
    signal.throwIfAborted()
    setImage(value)
  } else {
    const files = await remote.files()
    signal.throwIfAborted()
    remoteFiles.value = files
  }
  return 'Получено из буфера Windows'
}
async function send(signal: AbortSignal) {
  const remote = clipboard(props.peer, signal)
  if (mode.value === 'text') await remote.sendText(text.value)
  else if (image.value) await remote.sendImage(image.value)
  return 'Скопировано в буфер Windows'
}
async function pasteText(signal: AbortSignal) {
  let value: string
  try { value = await navigator.clipboard.readText() }
  catch { editor.value?.focus(); throw Error('paste_manually') }
  signal.throwIfAborted()
  textBytes(value).fill(0)
  text.value = value
  return 'Проверьте текст перед отправкой'
}
async function save(signal: AbortSignal) {
  if (!image.value) throw Error('unsupported')
  await saveImage(image.value, 'RemoteDesk.png', () => !signal.aborted && props.active)
  return 'Изображение передано для сохранения'
}
async function copyLocal() {
  if (mode.value === 'text') {
    try { await navigator.clipboard.writeText(text.value) }
    catch { editor.value?.focus(); editor.value?.select(); throw Error('copy_manually') }
  } else if (image.value) {
    try { await navigator.clipboard.write([new ClipboardItem({ 'image/png': image.value })]) }
    catch { throw Error('save_manually') }
  }
  return 'Скопировано на этом устройстве'
}
function preview(file: File) {
  void run(async signal => {
    const bytes = await checkedImage(file)
    bytes.fill(0)
    signal.throwIfAborted()
    setImage(file.slice(0, file.size, 'image/png'))
    return 'Проверьте изображение перед отправкой'
  })
}
function pick(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (file) preview(file)
}
function paste(event: ClipboardEvent) {
  if (mode.value === 'text') return
  event.preventDefault()
  if (!props.active || pending.value) return
  const files = Array.from(event.clipboardData?.files ?? [])
  error.value = ''; message.value = ''
  if (!files[0]) { error.value = 'Браузер не передал файлы. Используйте выбор файла.'; return }
  if (mode.value === 'png') preview(files[0])
  else if (props.peer.rights.write) {
    if (files.length > 128) { error.value = dataMessage(Error('queue_limit')); return }
    selection.value = files
  }
}
async function download(item: CopiedFile) {
  const name = item.path.at(-1)!
  await props.queue!.download(item.path.slice(0, -1), { name, size: item.size, folder: false, version: item.version, modified: 0 })
  if (!disposed) emit('files')
  return ''
}
async function upload() {
  props.queue!.upload([], selection.value.map(file => ({ path: [file.name], file })))
  emit('files')
  return ''
}
</script>

<template>
  <div class="clipboard-panel" @paste="paste">
    <p v-if="!active" class="notice" role="status">Связь прервана. Данные панели очищены.</p>
    <fieldset :disabled="!active || !!pending">
      <label>Формат
        <SelectControl v-model="mode">
          <option value="text">Текст</option>
          <option value="png">Изображение PNG</option>
          <option v-if="queue && (peer.rights.read || peer.rights.write)" value="files">Файлы</option>
        </SelectControl>
      </label>
      <template v-if="mode === 'text'">
        <textarea ref="editor" v-model="text" rows="5" aria-label="Текст буфера обмена" placeholder="Вставьте или введите текст" autocomplete="off" autocorrect="off" spellcheck="false" @input="message = ''; error = ''" />
        <div v-if="canPaste || canCopy" class="actions">
          <button v-if="canPaste" type="button" @click="run(pasteText)">Вставить здесь</button>
          <button v-if="canCopy" type="button" :disabled="!text" @click="run(copyLocal)">Копировать здесь</button>
        </div>
        <p class="small-note">До 64 КиБ в UTF-8. Можно вставить и скопировать вручную в поле.</p>
      </template>
      <template v-if="mode === 'png'">
        <img v-if="url" :src="url" alt="Изображение для обмена">
        <div class="actions">
          <input ref="picker" type="file" accept="image/png" hidden @change="pick">
          <button type="button" @click="picker?.click()">Выбрать PNG</button>
          <button v-if="image && canCopyImage" type="button" @click="run(copyLocal)">Копировать здесь</button>
          <button v-if="url" type="button" @click="run(save)">Сохранить PNG</button>
        </div>
        <p class="small-note">Выберите или вставьте PNG до 4 МиБ и 4 194 304 пикселей. При обмене с Windows прозрачность может потеряться.</p>
      </template>
      <div v-if="mode !== 'files'" class="actions">
        <button type="button" @click="run(receive)"><SolarIcon name="download" />Получить с ПК</button>
        <button type="button" class="primary" :disabled="mode === 'text' ? !text : !image" @click="run(send)">В буфер ПК</button>
      </div>
      <template v-else-if="queue">
        <template v-if="peer.rights.read">
          <p>Скопируйте в Проводнике до 8 файлов из RemoteDesk Share.</p>
          <button type="button" @click="run(receive)">Получить список из буфера ПК</button>
          <button v-for="item in remoteFiles" class="clipboard-entry" :key="item.path.join('/')" type="button" @click="run(() => download(item))">
            <SolarIcon name="download" />{{ item.path.join(' / ') }}
          </button>
        </template>
        <template v-if="peer.rights.write">
          <textarea readonly rows="2" aria-label="Вставка файлов" placeholder="Вставьте файлы с этого устройства" />
          <p v-if="selection.length">{{ selection.map(file => file.name).join(', ') }}</p>
          <button type="button" :disabled="!selection.length" @click="run(upload)">Загрузить в RemoteDesk Share</button>
          <p class="small-note">Если вставка недоступна, откройте «Файлы» и выберите «Загрузить».</p>
        </template>
      </template>
    </fieldset>
    <button v-if="pending" type="button" @click="pending.abort()">Отменить</button>
    <p v-if="message || pending" role="status">{{ pending ? 'Обмен…' : message }}</p>
    <p v-if="error" role="alert" class="error">{{ error }}</p>
    <p class="small-note">Получение заменяет содержимое панели. При закрытии панели оно очищается.</p>
  </div>
</template>
