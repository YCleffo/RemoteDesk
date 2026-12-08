<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { viewerState } from '../viewer'
import { ApiError, type Device } from '../identity'
import { startDesktop, type Phase, type Scope } from '../desktop'
import type { DesktopStats } from '../desktop-stats'
import RemoteInput from './RemoteInput.vue'
import ViewerPractice from './ViewerPractice.vue'

const props = defineProps<{ signedIn: boolean; online: boolean; apiAvailable: boolean; desktopAvailable: boolean; devices: Device[]; selected: string; loading: boolean }>()
const emit = defineEmits<{ 'update:selected': [id: string]; session: [active: boolean]; refresh: [] }>()
const state = computed(() => viewerState(props.signedIn, props.online, props.apiAvailable))
const activeDevices = computed(() => props.devices.filter(device => !device.revoked))
const currentDevice = computed(() => activeDevices.value.find(device => device.id === props.selected))
const panel = ref<HTMLElement | null>(null)
const fullscreen = ref(false)
const fullscreenSupported = ref(false)
const fullscreenError = ref('')
const fullscreenBusy = ref(false)
const practice = ref(false)
const scope = ref<Scope>('view')
const forceRelay = ref(false)
const phase = ref<Phase | null>(null)
const stream = ref<MediaStream | null>(null)
const frame = ref(false)
const stats = ref<DesktopStats | null>(null)
const result = ref('')
const video = ref<HTMLVideoElement | null>(null)
let session: ReturnType<typeof startDesktop> | undefined
let disposed = false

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
  ready: 'Выберите компьютер и начните сеанс. Запрос нужно подтвердить на Windows.',
}
const phases: Record<Phase, string> = {
  preparing: 'Запрос сеанса…', 'awaiting-approval': 'Ожидается подтверждение на Windows…',
  connecting: 'Устанавливаем соединение…', active: 'Подключено', recovering: 'Связь прервана. Переподключение…',
}
const errors: Record<string, string> = {
  host_offline: 'Агент не в сети. Запустите RemoteDesk Host в разблокированной сессии Windows.',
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
  stream.value = null; frame.value = false; phase.value = null; stats.value = null; result.value = message
  emit('session', false)
}

function connect() {
  if (session || !currentDevice.value || state.value !== 'ready' || !props.desktopAvailable || props.loading) return
  result.value = ''; phase.value = 'preparing'; practice.value = false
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
watch([video, stream], ([element, next]) => {
  if (element && next) { element.srcObject = next; void element.play().catch(() => undefined) }
}, { flush: 'post' })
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
async function toggleFullscreen() {
  if (!panel.value || fullscreenBusy.value || !fullscreenSupported.value) return
  const target = panel.value
  fullscreenBusy.value = true; fullscreenError.value = ''
  try {
    if (document.fullscreenElement === target) await document.exitFullscreen()
    else {
      await target.requestFullscreen()
      if (disposed && document.fullscreenElement === target) await document.exitFullscreen()
    }
  } catch {
    if (!disposed) fullscreenError.value = 'Полноэкранный режим недоступен.'
  } finally { if (!disposed) { syncFullscreen(); fullscreenBusy.value = false } }
}
</script>

<template>
  <section ref="panel" class="panel viewer-panel" aria-labelledby="viewer-title">
    <div class="toolbar viewer-toolbar">
      <h2 id="viewer-title">Рабочий стол</h2>
      <button v-if="phase" type="button" @click="end()">Завершить сеанс</button>
      <button v-if="fullscreenSupported" type="button" class="viewer-icon-button" :disabled="fullscreenBusy" :aria-label="fullscreen ? 'Выйти из полноэкранного режима' : 'Полноэкранный режим'" :title="fullscreen ? 'Выйти из полноэкранного режима' : 'Полноэкранный режим'" @click="toggleFullscreen">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path v-if="fullscreen" d="M3 9h6V3M21 9h-6V3M3 15h6v6M21 15h-6v6"/><path v-else d="M9 3H3v6M15 3h6v6M3 15v6h6M21 15v6h-6"/></svg>
      </button>
    </div>
    <p v-if="fullscreenError" role="status">{{ fullscreenError }}</p>
    <div v-if="state === 'ready' && !phase" class="viewer-device">
      <div class="viewer-fields">
        <label>Моё устройство
          <select :value="selected" :disabled="loading || !activeDevices.length" @change="emit('update:selected', ($event.target as HTMLSelectElement).value)">
            <option value="">Выбрать устройство</option>
            <option v-for="device in activeDevices" :key="device.id" :value="device.id">{{ device.name }}</option>
          </select>
        </label>
        <label>Доступ <select v-model="scope"><option value="view">Только просмотр</option><option value="control">Просмотр и управление</option></select></label>
      </div>
      <div class="viewer-actions">
        <div class="actions">
          <button type="button" class="primary" :disabled="!currentDevice || !desktopAvailable || loading" @click="connect">Подключиться</button>
          <button type="button" :disabled="loading" @click="emit('refresh')">Обновить</button>
        </div>
        <label class="check-option"><input v-model="forceRelay" type="checkbox"> Принудительно через TURN</label>
      </div>
      <p v-if="!desktopAvailable">Эта версия API не запускает сеансы рабочего стола.</p>
      <p v-if="!activeDevices.length">Нет зарегистрированных активных устройств. <a href="#devices">Добавить устройство</a></p>
      <p v-else-if="currentDevice">{{ currentDevice.online === undefined ? 'Состояние агента неизвестно' : currentDevice.online ? 'Агент был в сети при обновлении' : 'Агент не в сети при обновлении' }}</p>
    </div>
    <p v-if="result" role="status">{{ result }}</p>
    <div v-if="!phase" class="viewer-surface">
      <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M12 17v4M8 21h8"/></svg>
      <div><h3>Нет видеопотока</h3><p role="status">{{ messages[state] }}</p></div>
      <a v-if="state !== 'ready'" class="button" :href="state === 'unavailable' ? '#diagnostics' : '#devices'">{{ state === 'unavailable' ? 'Диагностика' : 'К устройствам' }}</a>
    </div>
    <template v-else>
      <p role="status">{{ phase === 'active' && !frame ? 'Соединение установлено. Ожидаем видео…' : phases[phase] }} <span v-if="pathLabel">· {{ pathLabel }}</span></p>
      <div v-if="stream" class="remote-screen">
        <video ref="video" autoplay muted playsinline aria-label="Удалённый экран" @playing="frame = true" />
        <RemoteInput v-if="scope === 'control' && frame && video" :video="video" :enabled="phase === 'active'" @input="session?.send($event)" />
      </div>
      <button v-if="stream && !frame" type="button" @click="video?.play().catch(() => undefined)">Запустить видео</button>
      <details v-if="phase === 'active' || phase === 'recovering'" class="viewer-stats">
        <summary>Статистика соединения</summary>
        <p v-if="phase === 'recovering'">Статистика появится после восстановления связи.</p>
        <p v-else-if="!stats">Браузер пока не предоставил статистику.</p>
        <template v-else>
          <dl>
            <div><dt>Маршрут</dt><dd>{{ pathLabel ?? 'Не определён' }}</dd></div>
            <div v-if="stats.browserRelayProtocol"><dt>Браузер → TURN</dt><dd>{{ stats.browserRelayProtocol.toUpperCase() }}</dd></div>
            <div><dt>Сетевой RTT</dt><dd>{{ metric(stats.rttMs, 'мс') }}</dd></div>
            <div><dt>Разрешение</dt><dd>{{ stats.resolution ? `${stats.resolution.width} × ${stats.resolution.height}` : '—' }}</dd></div>
            <div><dt>Видеокодек</dt><dd>{{ stats.codec === 'H264' ? 'H.264' : stats.codec ?? '—' }}</dd></div>
            <div><dt>Декодировано</dt><dd>{{ metric(stats.fps, 'кадр/с') }}</dd></div>
            <div><dt>Входящий видеобитрейт</dt><dd>{{ bitrate(stats.bitrateBps) }}</dd></div>
            <div><dt>Потери RTP-видео</dt><dd>{{ metric(stats.packetLossPercent, '%') }}</dd></div>
          </dl>
          <p>RTT показывает время обмена по сети, а не задержку от нажатия до изображения. Прочерк означает, что замер недоступен.</p>
        </template>
      </details>
    </template>
    <div v-if="!phase" class="viewer-local">
      <button type="button" :aria-expanded="practice" aria-controls="viewer-practice" @click="practice = !practice">{{ practice ? 'Закрыть тренажёр' : 'Попробовать режимы ввода' }}</button>
      <div id="viewer-practice" v-show="practice"><ViewerPractice v-if="practice" /></div>
    </div>
  </section>
</template>
