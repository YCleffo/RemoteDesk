<script setup lang="ts">
import { onUnmounted, ref } from 'vue'
import { localWebRTCProbe } from '../network'
import IconButton from './IconButton.vue'
import SolarIcon from './SolarIcon.vue'
import Disclosure from './Disclosure.vue'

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
  <Disclosure class="workspace-row" icon="diagnostics" label="Проверка WebRTC">
    <div class="toolbar network-probe-actions">
      <p>Проверка внутри браузера, без агента и TURN.</p>
      <IconButton v-if="busy" icon="close" label="Отменить проверку WebRTC" @click="controller?.abort()" />
      <button v-else type="button" @click="run"><SolarIcon name="diagnostics" />Проверить WebRTC</button>
    </div>
    <p role="status">{{ busy ? 'Установка тестового соединения…' : result }}</p>
  </Disclosure>
</template>
