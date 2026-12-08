<script setup lang="ts">
import { onUnmounted, ref } from 'vue'
import { localWebRTCProbe } from '../network'

const busy = ref(false)
const result = ref('')
let controller: AbortController | undefined
onUnmounted(() => controller?.abort())
async function run() {
  if (busy.value) return
  controller = new AbortController()
  busy.value = true
  result.value = ''
  try {
    const { rttMs } = await localWebRTCProbe(controller.signal)
    result.value = 'Локальный DataChannel работает · RTT ' + rttMs.toFixed(2) + ' мс.'
  } catch {
    result.value = controller.signal.aborted ? 'Проверка отменена.' : 'Локальный WebRTC не установил соединение.'
  } finally {
    busy.value = false
    controller = undefined
  }
}
</script>

<template>
  <div class="empty">
    <div class="toolbar">
      <h2>Диагностика сети</h2>
      <button v-if="busy" @click="controller?.abort()">Отменить</button>
      <button v-else type="button" @click="run">Проверить WebRTC</button>
    </div>
    <p>Проверка между двумя локальными WebRTC-пирами браузера. Без камеры, микрофона, экрана и внешних ICE-серверов. Не проверяет соединение с агентом или TURN.</p>
    <p role="status">{{ busy ? 'Установка тестового соединения…' : result }}</p>
  </div>
</template>
