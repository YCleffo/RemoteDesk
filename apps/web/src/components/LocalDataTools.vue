<script setup lang="ts">
import { computed, onUnmounted, ref, shallowRef } from 'vue'
import { hashSelectedFile, textBytes, validDigest } from '../local-data'
import { MAX_CLIPBOARD_BYTES, MAX_FILE_BYTES, validName } from '../../../../packages/web-sdk/data'

const selected = shallowRef<File | null>(null)
const fileInput = ref<HTMLInputElement | null>(null)
const digest = ref('')
const expected = ref('')
const fileStatus = ref('')
const busy = ref(false)
let controller: AbortController | undefined
let disposed = false

const comparison = computed(() => {
  if (!digest.value || !expected.value) return ''
  const normalized = expected.value.trim().toLowerCase()
  if (!validDigest(normalized)) return 'Введите 64 шестнадцатеричных символа.'
  return digest.value === normalized ? 'Контрольная сумма совпадает.' : 'Контрольная сумма не совпадает.'
})

function choose(event: Event) {
  if (busy.value) return
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  digest.value = ''; fileStatus.value = ''; selected.value = null
  if (!file) return
  if (!validName(file.name) || file.size > MAX_FILE_BYTES) {
    fileStatus.value = 'Файл не соответствует ограничениям имени или размера (100 МиБ).'
    input.value = ''
    return
  }
  selected.value = file
}
async function calculate() {
  if (busy.value || !selected.value) return
  const current = new AbortController()
  controller = current
  busy.value = true; digest.value = ''; fileStatus.value = 'Вычисление SHA-256…'
  try {
    const value = await hashSelectedFile(selected.value, current.signal)
    if (!disposed && !current.signal.aborted) {
      digest.value = value
      fileStatus.value = 'Контрольная сумма вычислена локально.'
    }
  } catch {
    if (!disposed) fileStatus.value = current.signal.aborted ? 'Проверка отменена.' : 'Не удалось прочитать файл или вычислить SHA-256.'
  } finally {
    if (!disposed) { busy.value = false; controller = undefined }
  }
}
function clearFile() {
  if (busy.value) return
  selected.value = null; digest.value = ''; expected.value = ''; fileStatus.value = ''
  if (fileInput.value) fileInput.value.value = ''
}
const text = ref('')
const textStatus = ref('')
const copying = ref(false)
const size = computed(() => {
  try {
    const bytes = textBytes(text.value)
    const length = bytes.length
    bytes.fill(0)
    return length
  } catch { return null }
})
const canCopy = computed(() => size.value !== null && !!text.value && !copying.value)
async function copyText() {
  if (!canCopy.value) return
  copying.value = true; textStatus.value = ''
  try {
    if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable')
    await navigator.clipboard.writeText(text.value)
    if (!disposed) textStatus.value = 'Текст скопирован в локальный буфер обмена.'
  } catch {
    if (!disposed) textStatus.value = 'Копирование недоступно. Выделите текст и скопируйте вручную.'
  } finally { if (!disposed) copying.value = false }
}
function clearText() { text.value = ''; textStatus.value = '' }
onUnmounted(() => {
  disposed = true; controller?.abort()
  selected.value = null; digest.value = ''; expected.value = ''; text.value = ''
})
</script>

<template>
  <section class="empty data-tools" aria-labelledby="local-data-title">
    <h2 id="local-data-title">Локальная проверка файлов и текста</h2>
    <p>Данные остаются в браузере. Передача на другое устройство не включена.</p>
    <div class="data-tools-grid">
      <div class="data-tool">
        <h3>Проверка SHA-256</h3>
        <label>Выберите файл (до 100 МиБ)
          <input ref="fileInput" type="file" :disabled="busy" @change="choose">
        </label>
        <p v-if="selected">{{ selected.name }} · {{ selected.size.toLocaleString('ru-RU') }} байт</p>
        <div class="actions">
          <button v-if="busy" type="button" @click="controller?.abort()">Отменить</button>
          <button v-else type="button" class="primary" :disabled="!selected" @click="calculate">Вычислить SHA-256</button>
          <button type="button" :disabled="busy" @click="clearFile">Очистить</button>
        </div>
        <p role="status">{{ fileStatus }}</p>
        <div v-if="digest" class="code"><code>{{ digest }}</code></div>
        <label>Ожидаемая контрольная сумма (необязательно)
          <input v-model="expected" type="text" maxlength="64" spellcheck="false" autocomplete="off">
        </label>
        <p v-if="comparison" role="status">{{ comparison }}</p>
      </div>
      <div class="data-tool">
        <h3>Обычный текст</h3>
        <label>Введите или вставьте текст вручную
          <textarea v-model="text" :maxlength="MAX_CLIPBOARD_BYTES" :disabled="copying" rows="4" spellcheck="false" autocomplete="off" @input="textStatus = ''"></textarea>
        </label>
        <p role="status">{{ size === null ? 'Недопустимый текст или превышен лимит 64 КиБ.' : size.toLocaleString('ru-RU') + ' / 65 536 байт UTF-8' }}</p>
        <div class="actions">
          <button type="button" :disabled="!canCopy" @click="copyText">Скопировать локально</button>
          <button type="button" :disabled="copying" @click="clearText">Очистить</button>
        </div>
        <p role="status">{{ textStatus }}</p>
      </div>
    </div>
  </section>
</template>
