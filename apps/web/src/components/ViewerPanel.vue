<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { viewerState } from '../viewer'
import { ApiError, type Device } from '../identity'
import { startDesktop, type Phase, type Scope } from '../desktop'
import type { DesktopStats } from '../desktop-stats'
import RemoteInput from './RemoteInput.vue'
import IconButton from './IconButton.vue'
import SolarIcon from './SolarIcon.vue'
import Disclosure from './Disclosure.vue'
import SelectControl from './SelectControl.vue'

const props = defineProps<{ signedIn: boolean; online: boolean; apiAvailable: boolean; desktopAvailable: boolean; devices: Device[]; selected: string; loading: boolean }>()
const emit = defineEmits<{ 'update:selected': [id: string]; session: [active: boolean] }>()
const state = computed(() => viewerState(props.signedIn, props.online, props.apiAvailable))
const localDevice = computed(() => props.devices.find(device => device.local && !device.revoked))
const activeDevices = computed(() => props.devices.filter(device => !device.revoked && !device.local))
const currentDevice = computed(() => activeDevices.value.find(device => device.id === props.selected))
const panel = ref<HTMLElement | null>(null)
const fullscreen = ref(false)
const fullscreenSupported = ref(false)
const fullscreenError = ref('')
const fullscreenBusy = ref(false)
const scope = ref<Scope>('view')
const forceRelay = ref(false)
const phase = ref<Phase | null>(null)
const stream = ref<MediaStream | null>(null)
const frame = ref(false)
const videoSlow = ref(false)
const stats = ref<DesktopStats | null>(null)
const result = ref('')
const video = ref<HTMLVideoElement | null>(null)
let session: ReturnType<typeof startDesktop> | undefined
let disposed = false
let lastFrameAt = 0

const pathLabel = computed(() => stats.value?.path === 'direct' ? 'Прямое соединение' : stats.value?.path === 'relay' ? 'TURN' : undefined)
const numberFormat = new Intl.NumberFormat('ru-RU', { maximumFractionDigits: 1 })
function metric(value: number | undefined, unit: string) {
  return value === undefined ? '—' : `${numberFormat.format(value)} ${unit}`
}
function bitrate(value: number | undefined) {
  if (value === undefined) return '—'
  if (value >= 1_000_000) return metric(value / 1_000_000, 'Мбит/с')
  if (value >= 1_000) return metric(value / 1_000, 'кбит/с')
  return metric(value, 'бит/с')
}

const messages = {
  'sign-in': 'Войдите в аккаунт для выбора своего устройства.',
  offline: 'Нет сетевого подключения. Удалённая сессия недоступна.',
  unavailable: 'API недоступен. Проверьте подключение в разделе диагностики.',
  ready: '',
}
const phases: Record<Phase, string> = {
  preparing: 'Запрос сеанса…', 'awaiting-approval': 'Ожидается подтверждение на Windows…',
  connecting: 'Устанавливаем соединение…', active: 'Подключено', recovering: 'Связь прервана. Переподключение…',
}
const errors: Record<string, string> = {
  host_offline: 'Агент не в сети. Запустите RemoteDesk Host в разблокированной сессии Windows.',
  local_device: 'Это текущий компьютер. Для подключения откройте RemoteDesk на другом устройстве.',
  host_busy: 'На этом компьютере уже запрошен или открыт сеанс.',
  unauthenticated: 'Сессия входа истекла или доступ отозван.',
  not_found: 'Устройство недоступно или доступ отозван.',
  desktop_ended: 'Сеанс завершён, отклонён или разрешение истекло.',
  desktop_denied: 'Владелец отклонил подключение на Windows.',
  desktop_signal_unavailable: 'Сеанс завершён или разрешение истекло.',
  secure_browser_required: 'Откройте сайт по HTTPS в браузере с WebRTC.',
  h264_unavailable: 'Браузер не предложил H.264 для WebRTC.',
  turn_not_configured: 'На сервере не настроен TURN.',
  peer_unreachable: 'Не удалось установить или восстановить WebRTC-соединение.',
}

function end(message = 'Сеанс завершён.') {
  if (!session) return
  session.close(); session = undefined
  video.value?.pause()
  if (video.value) video.value.srcObject = null
  stream.value?.getTracks().forEach(track => track.stop())
  stream.value = null; frame.value = false; videoSlow.value = false; phase.value = null; stats.value = null; result.value = message
  if (panel.value && document.fullscreenElement === panel.value) void document.exitFullscreen().catch(() => undefined)
  emit('session', false)
}

function connect() {
  if (session || !currentDevice.value || currentDevice.value.online === false || state.value !== 'ready' || !props.desktopAvailable || props.loading) return
  result.value = ''; fullscreenError.value = ''; phase.value = 'preparing'
  if (fullscreenSupported.value && !fullscreen.value) void toggleFullscreen(false)
  const started = startDesktop(currentDevice.value.id, scope.value, forceRelay.value, {
    phase: next => { phase.value = next },
    video: next => { stream.value = next },
    stats: sample => { stats.value = sample },
  })
  session = started; emit('session', true)
  void started.done.then(() => {
    if (session === started) end()
  }, (error: unknown) => {
    if (session !== started) return
    const code = error instanceof ApiError ? error.code : error instanceof Error ? error.message : ''
    end(error instanceof DOMException && error.name === 'AbortError'
      ? 'Связь не восстановилась до истечения разрешения.' : errors[code] ?? 'Не удалось подключиться.')
  })
}
watch([video, stream], ([element, next], _, onCleanup) => {
  if (!element || !next) return
  frame.value = false; videoSlow.value = false
  let callback: number | undefined
  function presented() { lastFrameAt = performance.now(); frame.value = true; videoSlow.value = false }
  const onFrame = () => { presented(); callback = element.requestVideoFrameCallback(onFrame) }
  if (typeof element.requestVideoFrameCallback === 'function') callback = element.requestVideoFrameCallback(onFrame)
  else element.addEventListener('timeupdate', presented)
  element.srcObject = next; void element.play().catch(() => undefined)
  onCleanup(() => {
    if (callback !== undefined) element.cancelVideoFrameCallback(callback)
    element.removeEventListener('timeupdate', presented)
  })
}, { flush: 'post' })
watch(phase, (next, _, onCleanup) => {
  if (next !== 'active') return
  lastFrameAt = performance.now(); videoSlow.value = false
  const watchdog = window.setInterval(() => { videoSlow.value = performance.now() - lastFrameAt > 3500 }, 500)
  onCleanup(() => window.clearInterval(watchdog))
})
watch([() => props.signedIn, currentDevice], ([signedIn, device]) => { if (!signedIn || !device) end() }, { flush: 'sync' })
function closePage() { end() }
function syncFullscreen() {
  fullscreen.value = !!panel.value && document.fullscreenElement === panel.value
}
onMounted(() => {
  fullscreenSupported.value = !!document.fullscreenEnabled && typeof panel.value?.requestFullscreen === 'function'
  document.addEventListener('fullscreenchange', syncFullscreen)
  window.addEventListener('pagehide', closePage)
})
onBeforeUnmount(() => {
  disposed = true
  end()
  window.removeEventListener('pagehide', closePage)
  document.removeEventListener('fullscreenchange', syncFullscreen)
  if (panel.value && document.fullscreenElement === panel.value) void document.exitFullscreen().catch(() => undefined)
})
async function toggleFullscreen(report = true) {
  if (!panel.value || fullscreenBusy.value || !fullscreenSupported.value) return
  const target = panel.value
  fullscreenBusy.value = true; fullscreenError.value = ''
  try {
    if (document.fullscreenElement === target) await document.exitFullscreen()
    else {
      await target.requestFullscreen()
      if ((disposed || !phase.value) && document.fullscreenElement === target) await document.exitFullscreen()
    }
  } catch {
    if (report && !disposed) fullscreenError.value = 'Браузер не скрыл свои панели. Рабочий стол занимает всё доступное окно.'
  } finally { if (!disposed) { syncFullscreen(); fullscreenBusy.value = false } }
}
function saveFrame() {
  const source = video.value
  if (!source || !frame.value || videoSlow.value || phase.value !== 'active') return
  const canvas = document.createElement('canvas')
  canvas.width = source.videoWidth; canvas.height = source.videoHeight
  const ctx = canvas.getContext('2d')
  if (!ctx || !canvas.width || !canvas.height) return
  try {
    ctx.drawImage(source, 0, 0)
    canvas.toBlob(blob => {
      if (!blob) { if (phase.value) fullscreenError.value = 'Не удалось сохранить снимок.'; return }
      if (video.value !== source || phase.value !== 'active') return
      const url = URL.createObjectURL(blob)
      const download = document.createElement('a')
      download.href = url; download.download = 'remotedesk.png'; download.click()
      window.setTimeout(() => URL.revokeObjectURL(url), 1000)
    }, 'image/png')
  } catch { fullscreenError.value = 'Браузер не разрешил сохранить этот кадр.' }
}
</script>

<template>
  <section ref="panel" class="viewer-panel" :class="{ 'viewer-session': phase }" aria-labelledby="viewer-title">
    <div class="toolbar viewer-toolbar">
      <h2 id="viewer-title">Рабочий стол</h2>
      <IconButton v-if="frame && !videoSlow && phase === 'active'" icon="camera" label="Сохранить снимок рабочего стола" @click="saveFrame" />
      <IconButton v-if="phase" icon="stop" label="Завершить сеанс" @click="end()" />
      <IconButton v-if="phase && fullscreenSupported" :icon="fullscreen ? 'minimize' : 'maximize'" :disabled="fullscreenBusy" :label="fullscreen ? 'Выйти из полноэкранного режима' : 'Полноэкранный режим'" @click="toggleFullscreen()" />
    </div>
    <p v-if="fullscreenError" role="status">{{ fullscreenError }}</p>
    <div v-if="state === 'ready' && !phase" class="viewer-device">
      <p v-if="localDevice" class="local-device-note"><strong>{{ localDevice.name }}</strong> · этот компьютер. Чтобы управлять им, откройте RemoteDesk на другом устройстве.</p>
      <div v-if="activeDevices.length" class="viewer-fields">
        <label>Куда подключиться
          <SelectControl :model-value="selected" :disabled="loading" @update:model-value="emit('update:selected', $event)">
            <option value="">Выбрать устройство</option>
            <option v-for="device in activeDevices" :key="device.id" :value="device.id" :disabled="device.online === false">{{ device.name }}{{ device.online === false ? ' — не в сети' : '' }}</option>
          </SelectControl>
        </label>
        <label>Доступ <SelectControl v-model="scope"><option value="view">Только просмотр</option><option value="control">Просмотр и управление</option></SelectControl></label>
        <div class="viewer-actions"><button type="button" class="primary" :disabled="!currentDevice || currentDevice.online === false || !desktopAvailable || loading" @click="connect"><SolarIcon name="viewer" />Подключиться</button></div>
      </div>
      <Disclosure v-if="activeDevices.length" class="viewer-advanced" icon="settings" label="Параметры подключения">
        <label class="check-option"><span class="checkbox"><input v-model="forceRelay" type="checkbox"><SolarIcon name="check" /></span>Через TURN</label>
      </Disclosure>
      <p v-if="!desktopAvailable">Эта версия API не запускает сеансы рабочего стола.</p>
      <p v-if="!activeDevices.length">Нет других привязанных компьютеров. <a href="#devices">Открыть список устройств</a></p>
      <p v-else-if="currentDevice && currentDevice.online !== true">{{ currentDevice.online === undefined ? 'Состояние агента неизвестно' : 'Компьютер не в сети' }}</p>
    </div>
    <p v-if="result" role="status">{{ result }}</p>
    <div v-if="!phase && state !== 'ready'" class="viewer-surface">
      <SolarIcon name="monitor" />
      <p role="status">{{ messages[state] }}</p>
      <a class="button" :href="state === 'unavailable' ? '#diagnostics' : '#devices'">{{ state === 'unavailable' ? 'Диагностика' : 'К устройствам' }}</a>
    </div>
    <template v-if="phase">
      <div class="remote-screen">
        <video v-if="stream" ref="video" autoplay muted playsinline aria-label="Удалённый экран" />
        <RemoteInput v-if="frame && video" :video="video" :enabled="scope === 'control' && phase === 'active' && !videoSlow" @input="session?.send($event)" />
        <div v-if="phase !== 'active' || !frame || videoSlow" class="viewer-session-status" role="status">
          <p>{{ phase === 'active' ? videoSlow ? 'Видеокадры не поступают. Проверьте выбранный монитор и статистику.' : 'Соединение установлено. Ожидаем видео…' : phases[phase] }}</p>
          <button v-if="stream && !frame" type="button" @click="video?.play().catch(() => undefined)"><SolarIcon name="viewer" />Запустить видео</button>
        </div>
      </div>
      <Disclosure v-if="phase === 'active' || phase === 'recovering'" class="viewer-stats" icon="chart" label="Статистика соединения">
        <p v-if="phase === 'recovering'">Статистика появится после восстановления связи.</p>
        <p v-else-if="!stats">Браузер пока не предоставил статистику.</p>
        <template v-else>
          <dl>
            <div><dt>Маршрут</dt><dd>{{ pathLabel ?? 'Не определён' }}</dd></div>
            <div v-if="stats.browserRelayProtocol"><dt>Браузер до TURN</dt><dd>{{ stats.browserRelayProtocol.toUpperCase() }}</dd></div>
            <div><dt>Сетевой RTT</dt><dd>{{ metric(stats.rttMs, 'мс') }}</dd></div>
            <div><dt>Буфер видео</dt><dd>{{ metric(stats.videoBufferMs, 'мс') }}</dd></div>
            <div><dt>Декодирование кадра</dt><dd>{{ metric(stats.videoDecodeMs, 'мс') }}</dd></div>
            <div><dt>Разрешение</dt><dd>{{ stats.resolution ? `${stats.resolution.width} × ${stats.resolution.height}` : '—' }}</dd></div>
            <div><dt>Видеокодек</dt><dd>{{ stats.codec === 'H264' ? 'H.264' : stats.codec ?? '—' }}</dd></div>
            <div><dt>Декодировано</dt><dd>{{ metric(stats.fps, 'кадр/с') }}</dd></div>
            <div><dt>Входящий видеобитрейт</dt><dd>{{ bitrate(stats.bitrateBps) }}</dd></div>
            <div><dt>Потери RTP-видео</dt><dd>{{ metric(stats.packetLossPercent, '%') }}</dd></div>
          </dl>
          <p>RTT показывает время обмена по сети, а не задержку от нажатия до изображения. Прочерк означает, что замер недоступен.</p>
        </template>
      </Disclosure>
    </template>
  </section>
</template>
