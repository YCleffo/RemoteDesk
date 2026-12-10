<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { useIdentityStore } from '../identity'
import { deviceWebRTCProbe, type ProbePhase } from '../network'
import IconButton from './IconButton.vue'
import SolarIcon from './SolarIcon.vue'
import Disclosure from './Disclosure.vue'
import SelectControl from './SelectControl.vue'

const store = useIdentityStore()
const devices = computed(() => store.devices.filter(device => !device.revoked && !device.local))
const selected = defineModel<string>('selected', { required: true })
const grant = ref('')
const busy = ref(false)
const result = ref('')
const phase = ref<ProbePhase>('preparing')
const phaseText: Record<ProbePhase, string> = {
  preparing: 'Подготовка диагностики…',
  'awaiting-approval': 'Ожидание локального подтверждения и ответа агента…',
  'retrying-signaling': 'Временная ошибка связи. Повторяем чтение ответа…',
  connecting: 'Установка тестового WebRTC-соединения…',
  'recovering-peer': 'Кратковременный разрыв. Ожидание восстановления…',
  verifying: 'Проверка разрешения перед тестовым сообщением…',
}
let controller: AbortController | undefined
let runningDevice = ''
let disposed = false
watch([devices, selected], ([list, id]) => {
  if (runningDevice && (runningDevice !== id || !list.some(device => device.id === runningDevice))) controller?.abort()
  if (id && !list.some(device => device.id === id)) selected.value = ''
})
onUnmounted(() => { disposed = true; controller?.abort() })
async function run() {
  if (busy.value || !devices.value.some(d => d.id === selected.value)) return
  const current = new AbortController()
  controller = current
  runningDevice = selected.value
  busy.value = true; grant.value = ''; result.value = ''; phase.value = 'preparing'
  try {
    const { rttMs } = await deviceWebRTCProbe(runningDevice, current.signal, id => { grant.value = id }, next => { phase.value = next })
    result.value = 'Агент ответил — RTT ' + rttMs.toFixed(2) + ' мс.'
  } catch {
    result.value = current.signal.aborted ? 'Проверка отменена.' : 'Проверка завершилась без ответа. Для новой попытки снова подтвердите диагностику на устройстве.'
  } finally {
    busy.value = false; controller = undefined; grant.value = ''; runningDevice = ''
    if (!disposed && store.account) await store.run(() => store.load())
  }
}
</script>

<template>
  <Disclosure v-if="devices.length" class="workspace-row" icon="link" label="Связь с агентом">
    <p>Проверка без доступа к экрану, клавиатуре и файлам.</p>
    <div class="probe-actions">
      <label>Устройство
        <SelectControl v-model="selected" :disabled="busy">
          <option value="" disabled>Выбрать устройство</option>
          <option v-for="device in devices" :key="device.id" :value="device.id">{{ device.name }}</option>
        </SelectControl>
      </label>
      <IconButton v-if="busy" icon="close" label="Отменить проверку связи" @click="controller?.abort()" />
      <button v-else :disabled="!devices.some(d => d.id === selected)" @click="run"><SolarIcon name="link" />Проверить связь</button>
    </div>
    <div v-if="grant" class="code">
      <p>На выбранном компьютере выполните в локальной консоли в течение 90 секунд:</p>
      <code>.\target\debug\remotedesk-agent.exe diagnostic --grant {{ grant }} --confirm-local-probe</code>
    </div>
    <p role="status">{{ busy ? phaseText[phase] : result }}</p>
  </Disclosure>
</template>
