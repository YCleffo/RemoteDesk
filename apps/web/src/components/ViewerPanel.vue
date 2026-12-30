<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { viewerState } from '../viewer'
import { ApiError, type Device } from '../identity'
import { startDesktop, type Phase, type Scope } from '../desktop'
import { opusCodecs, type VideoQuality } from '../desktop-media'
import { usePlayback } from '../use-playback'
import type { DesktopStats } from '../desktop-stats'
import RemoteInput from './RemoteInput.vue'
import IconButton from './IconButton.vue'
import SolarIcon from './SolarIcon.vue'
import ViewerStats from './ViewerStats.vue'
import RemoteKeyboard from './RemoteKeyboard.vue'
import AppearanceSettings from './AppearanceSettings.vue'
import ConnectionSettings from './ConnectionSettings.vue'
import { routes, useConnectionSettings } from '../connection-settings'
import type { KeyboardVersion } from '../desktop-input'
import RemoteFiles from './RemoteFiles.vue'
import RemoteClipboard from './RemoteClipboard.vue'
import { saveImage } from '../save'
import { dataMessage, fileQueue, type FileQueue } from '../file-queue'
import { rights, rightNames, type DataLink, type DataRights, type Right } from '../desktop-data'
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
const prefs = useConnectionSettings().prefs
const bufferRejected = ref(false)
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

const titles = { menu: 'Меню', appearance: 'Оформление', connection: 'Параметры подключения', keyboard: 'Клавиатура', pointer: 'Указатель', stats: 'Статистика соединения', files: 'Файлы', clipboard: 'Буфер обмена' }
const requested = ref<DataRights>({})
const data = shallowRef<DataLink>()
const queue = shallowRef<FileQueue>()
const folder = ref<string[]>([])
const startTransfers = ref(false)
const dataActive = computed(() => phase.value === 'active' && props.online)
const dataSupported = computed(() => currentDevice.value?.dataVersion === 1)
const mediaSupported = computed(() => currentDevice.value?.mediaVersion === 1)
const wantAudio = ref(false)
const monitorCount = computed(() => {
  const count = currentDevice.value?.monitorCount ?? 0
  return mediaSupported.value && Number.isInteger(count) && count >= 2 && count <= 8 ? count : 0
})
const multi = ref(false)
const monitors = ref(0)
const monitor = ref(0)
const switching = ref(false)
let published: number | undefined
function switchMonitor(value: string) {
  const index = Number(value)
  remote.value?.release()
  remote.value?.resetZoom()
  if (!session?.switchMonitor(index)) return
  monitor.value = index
  switching.value = true
  published = undefined
  dismiss()
}
watch(monitorCount, () => { if (!session) multi.value = false })
const opusAvailable = opusCodecs().length > 0
const playback = usePlayback(dataActive, muted => session?.setMuted(muted))
const effective = ref<VideoQuality>('balanced')
watch([() => prefs.profile, () => prefs.fps, () => prefs.bitrate, () => prefs.software, () => prefs.buffer],
  () => session?.setVideo(prefs))
watch([() => props.selected, mediaSupported], () => {
  if (!session) { multi.value = false; wantAudio.value = false }
})
const selectedRights = computed(() => rights.filter(key => requested.value[key]))
function changeRight(key: Right, event: Event) {
  const checked = (event.target as HTMLInputElement).checked
  const next = { ...requested.value, [key]: checked }
  if (!checked && key === 'list') next.read = next.write = false
  if (!next.write) next.folders = next.replace = false
  requested.value = Object.fromEntries(rights.filter(k => next[k]).map(k => [k, true]))
}
watch([scope, () => props.selected, dataSupported], () => { if (!session) requested.value = {} })
type Page = keyof typeof titles
const page = ref<Page | null>(null)
const dialog = ref<HTMLDialogElement>()
const trigger = ref<HTMLButtonElement>()
const remote = ref<InstanceType<typeof RemoteInput>>()
const keyboard = ref<KeyboardVersion | null>(null)
const pointerMode = ref<'direct' | 'trackpad'>('direct')
const zoomed = ref(false)
const drag = ref(false)
const needsPlay = ref(false)
const playing = computed(() => phase.value === 'active' && !switching.value && frame.value && !videoSlow.value && !needsPlay.value)
const control = computed(() => playing.value && props.online && scope.value === 'control' && !!keyboard.value)
const busyMessage = computed(() => !props.online ? 'Нет сети' : !playing.value ? 'Ожидаем видео' : 'Ожидаем канал ввода')
async function open(next: Page) {
  const previous = page.value
  if (next === 'files') startTransfers.value = previous === 'clipboard'
  page.value = next
  await nextTick()
  const el = dialog.value
  if (!el || !page.value) return
  if (!el.open) el.showModal()
  el.scrollTop = 0
  const focus = next === 'menu' && previous ? el.querySelector<HTMLElement>('[data-page="' + previous + '"]') : null
  ;(focus ?? el.querySelector<HTMLElement>('[data-close]'))?.focus({ preventScroll: true })
}
function dismiss() {
  if (!page.value) return
  page.value = null
  dialog.value?.close()
  trigger.value?.focus({ preventScroll: true })
}
function prepareDrag() {
  dismiss()
  remote.value?.armDrag()
}
function play() {
  const element = video.value
  if (!element) return
  needsPlay.value = false
  void element.play().catch(() => { if (element === video.value) needsPlay.value = true })
}
watch(control, value => { if (!value && (page.value === 'keyboard' || page.value === 'pointer')) dismiss() })
function fitDialog() {
  const viewport = window.visualViewport
  if (!viewport || !panel.value) return
  panel.value.style.setProperty('--visual-height', viewport.height + 'px')
  panel.value.style.setProperty('--visual-top', viewport.offsetTop + 'px')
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
  host_data_unavailable: 'Агент не поддерживает выбранные права. Обновите агент и список устройств.',
  invalid_session: 'Параметры сеанса не совпали. Подключение остановлено.',
  unauthenticated: 'Сессия входа истекла или доступ отозван.',
  not_found: 'Устройство недоступно или доступ отозван.',
  desktop_ended: 'Сеанс завершён, отклонён или разрешение истекло.',
  desktop_denied: 'Владелец отклонил подключение на Windows.',
  desktop_signal_unavailable: 'Сеанс завершён или разрешение истекло.',
  lease_expired: 'Связь не восстановилась до истечения разрешения.',
  secure_browser_required: 'Откройте сайт по HTTPS в браузере с WebRTC.',
  monitor_timeout: 'Новый монитор не ответил. Проверьте подключение экранов в Windows.',
  opus_unavailable: 'В браузере нет кодека Opus. Подключитесь без звука.',
  h264_unavailable: 'Браузер не предложил H.264 для WebRTC.',
  turn_protocol_unavailable: 'Сервер не предлагает TURN с выбранным протоколом. Измените маршрут в меню.',
  turn_not_configured: 'На сервере не настроен TURN.',
  peer_unreachable: 'Не удалось установить или восстановить WebRTC-соединение.',
}

function end(message = 'Сеанс завершён.') {
  if (!session) return
  dismiss()
  queue.value?.close()
  queue.value = undefined; data.value = undefined; folder.value = []; requested.value = {}
  multi.value = false; monitors.value = monitor.value = 0; switching.value = false; published = undefined
  playback.reset(); wantAudio.value = false; effective.value = 'balanced'
  session.close(); session = undefined
  scope.value = 'view'; bufferRejected.value = false
  keyboard.value = null; needsPlay.value = false; fullscreenError.value = ''; zoomed.value = false; drag.value = false
  video.value?.pause()
  if (video.value) video.value.srcObject = null
  stream.value?.getTracks().forEach(track => track.stop())
  stream.value = null; frame.value = false; videoSlow.value = false; phase.value = null; stats.value = null; result.value = message
  if (panel.value && document.fullscreenElement === panel.value) void document.exitFullscreen().catch(() => undefined)
  emit('session', false)
}

function connect() {
  if (session || !currentDevice.value || currentDevice.value.online === false || state.value !== 'ready' || !props.desktopAvailable || props.loading) return
  dismiss()
  result.value = ''; fullscreenError.value = ''; phase.value = 'preparing'
  pointerMode.value = prefs.pointer
  if (prefs.fullscreen && fullscreenSupported.value && !fullscreen.value) void toggleFullscreen(false)
  monitors.value = multi.value ? monitorCount.value : 0
  const started = startDesktop(currentDevice.value.id, scope.value, prefs.route, {
    phase: next => {
      if (next === 'recovering') {
        remote.value?.release()
        frame.value = false
      }
      phase.value = next
    },
    video: next => { stream.value = next },
    stats: sample => { stats.value = sample },
    published: index => { published = index },
    audio: next => { playback.stream.value = next },
    unavailable: () => { playback.unavailable.value = true },
    bufferRejected: value => { bufferRejected.value = value },
    quality: value => { effective.value = value },
    keyboard: version => { keyboard.value = version },
    data: link => {
      data.value = link
      if (link.rights.list) queue.value = fileQueue(link)
    },
  }, requested.value, { supported: mediaSupported.value, audio: wantAudio.value, monitors: monitors.value, video: prefs })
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
  function presented() {
    lastFrameAt = performance.now(); frame.value = phase.value === 'active'; videoSlow.value = false
    if (published !== undefined && session?.presentMonitor(published)) {
      switching.value = false; published = undefined
    }
  }
  const onFrame = () => { presented(); callback = element.requestVideoFrameCallback(onFrame) }
  if (typeof element.requestVideoFrameCallback === 'function') callback = element.requestVideoFrameCallback(onFrame)
  else element.addEventListener('timeupdate', presented)
  element.srcObject = next; play()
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
  fitDialog()
  fullscreen.value = !!panel.value && document.fullscreenElement === panel.value
}
onMounted(() => {
  fitDialog()
  window.visualViewport?.addEventListener('resize', fitDialog)
  window.visualViewport?.addEventListener('scroll', fitDialog)
  fullscreenSupported.value = !!document.fullscreenEnabled && typeof panel.value?.requestFullscreen === 'function'
  document.addEventListener('fullscreenchange', syncFullscreen)
  window.addEventListener('pagehide', closePage)
})
onBeforeUnmount(() => {
  disposed = true
  window.visualViewport?.removeEventListener('resize', fitDialog)
  window.visualViewport?.removeEventListener('scroll', fitDialog)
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
const snapshotBusy = ref(false)
async function saveFrame() {
  const source = video.value
  if (!source || !frame.value || videoSlow.value || phase.value !== 'active') return
  const canvas = document.createElement('canvas')
  canvas.width = source.videoWidth; canvas.height = source.videoHeight
  const ctx = canvas.getContext('2d')
  if (!ctx || !canvas.width || !canvas.height || snapshotBusy.value) return
  snapshotBusy.value = true
  fullscreenError.value = ''
  try {
    ctx.drawImage(source, 0, 0)
    const image = new Promise<Blob>((resolve, reject) => canvas.toBlob(blob => {
      if (blob) resolve(blob)
      else reject(Error('frame_unavailable'))
    }, 'image/png'))
    await saveImage(image, 'remotedesk.png', () => video.value === source && playing.value)
  } catch (error) {
    if (video.value !== source || (error instanceof DOMException && error.name === 'AbortError')) return
    fullscreenError.value = error instanceof Error && ['native_save_unavailable', 'picker_denied'].includes(error.message)
      ? dataMessage(error) : 'Не удалось сохранить снимок.'
  } finally { snapshotBusy.value = false; canvas.width = canvas.height = 0 }
}
</script>

<template>
  <section ref="panel" class="viewer-panel" :class="{ 'viewer-session': phase }" aria-label="Рабочий стол">
    <template v-if="!phase">
      <h2>Рабочий стол</h2>
      <div v-if="state === 'ready'" class="viewer-device">
        <p v-if="localDevice" class="local-device-note"><strong>{{ localDevice.name }}</strong> · этот компьютер. Чтобы управлять им, откройте RemoteDesk на другом устройстве.</p>
        <div v-if="activeDevices.length" class="viewer-fields">
          <label>Куда подключиться
            <SelectControl :model-value="selected" :disabled="loading" @update:model-value="emit('update:selected', $event)">
              <option value="">Выбрать устройство</option>
              <option v-for="device in activeDevices" :key="device.id" :value="device.id" :disabled="device.online === false">{{ device.name }}{{ device.online === false ? ' — не в сети' : '' }}</option>
            </SelectControl>
          </label>
          <div class="viewer-actions"><button type="button" class="primary" :disabled="!currentDevice || currentDevice.online === false || !desktopAvailable || loading" @click="connect"><SolarIcon name="viewer" />Подключиться</button></div>
        </div>
        <p v-if="activeDevices.length" class="connection-summary">{{ scope === 'control' ? 'Просмотр и управление' : 'Только просмотр' }} · {{ routes[prefs.route] }}{{ wantAudio ? ' · Со звуком' : '' }}{{ multi ? ' · Мониторы ' + monitorCount : '' }}</p>
        <p v-if="selectedRights.length">{{ selectedRights.map(key => rightNames[key]).join(' · ') }}</p>
        <p v-if="!desktopAvailable">Эта версия API не запускает сеансы рабочего стола.</p>
        <p v-if="!activeDevices.length">Нет других привязанных компьютеров. <a href="#devices">Открыть список устройств</a></p>
        <p v-else-if="currentDevice && currentDevice.online !== true">{{ currentDevice.online === undefined ? 'Состояние агента неизвестно' : 'Компьютер не в сети' }}</p>
      </div>
      <div v-else class="viewer-surface">
        <SolarIcon name="monitor" />
        <p role="status">{{ messages[state] }}</p>
        <a class="button" :href="state === 'unavailable' ? '#diagnostics' : '#devices'">{{ state === 'unavailable' ? 'Диагностика' : 'К устройствам' }}</a>
      </div>
      <p v-if="result" role="status">{{ result }}</p>
    </template>
    <div v-else class="remote-screen">
      <audio v-if="wantAudio" ref="playbackElement" aria-label="Звук воспроизведения ПК" />
      <video v-if="stream" ref="video" autoplay muted playsinline disablepictureinpicture aria-label="Удалённый экран" />
      <RemoteInput v-if="frame && video" ref="remote" :video="video" :enabled="control" :version="keyboard ?? 1"
        :blocked="!!page" :mode="pointerMode" @input="session?.send($event)" @zoom="zoomed = $event" @drag="drag = $event" />
      <div v-if="!playing" class="viewer-session-status" role="status">
        <p>{{ needsPlay ? 'Браузер приостановил видео.' : phase === 'active' ? switching ? 'Переключаем монитор…' : videoSlow ? 'Нет новых кадров. Проверьте монитор и связь.' : 'Ожидаем видео…' : phases[phase] }}</p>
        <button v-if="stream && needsPlay" type="button" @click="play"><SolarIcon name="viewer" />Запустить видео</button>
      </div>
      <p v-if="playing && !page && (playback.blocked.value || playback.unavailable.value)" class="drag-status" role="status">{{ playback.unavailable.value ? 'Звук ПК недоступен' : 'Для звука откройте меню' }}</p>
      <p v-else-if="drag" class="drag-status" role="status">Следующее касание перетаскивает объект</p>
    </div>
    <button v-if="phase || (state === 'ready' && activeDevices.length)" ref="trigger" type="button"
      class="viewer-menu-trigger" aria-haspopup="dialog" :aria-expanded="!!page" @click="open('menu')">
      <SolarIcon name="settings" />Меню
    </button>
    <dialog v-if="page" ref="dialog" class="viewer-dialog" :data-panel="page" aria-labelledby="viewer-dialog-title"
      @cancel.prevent="dismiss" @click.self="dismiss">
      <div class="panel-content">
        <div class="panel-heading">
          <IconButton v-if="page !== 'menu'" icon="chevron" label="Назад в меню" @click="open('menu')" />
          <h2 id="viewer-dialog-title">{{ page === 'menu' && !phase ? 'Параметры подключения' : titles[page] }}</h2>
          <IconButton data-close icon="close" label="Закрыть панель" @click="dismiss" />
        </div>
        <template v-if="page === 'menu'">
          <template v-if="!phase">
            <label>Доступ <SelectControl v-model="scope"><option value="view">Только просмотр</option><option value="control">Просмотр и управление</option></SelectControl></label>
            <fieldset v-if="scope === 'control' && dataSupported" class="data-rights">
              <legend>Права на этот сеанс</legend>
              <label v-for="key in rights" :key="key" class="check-option">
                <span class="checkbox">
                  <input type="checkbox" :name="key" :checked="!!requested[key]"
                    :disabled="((key === 'read' || key === 'write') && !requested.list) || ((key === 'folders' || key === 'replace') && !requested.write)"
                    @change="changeRight(key, $event)">
                  <SolarIcon name="check" />
                </span>{{ rightNames[key] }}
              </label>
              <p class="small-note">Файлы доступны в папке RemoteDesk Share в профиле Windows.</p>
            </fieldset>
            <p v-else-if="currentDevice" class="small-note">{{ scope === 'view' ? 'Для ввода и обмена данными выберите управление.' : 'Для обмена данными нужен обновлённый агент Windows.' }}</p>
            <template v-if="mediaSupported">
              <label v-if="monitorCount" class="check-option"><span class="checkbox"><input v-model="multi" name="monitors" type="checkbox"><SolarIcon name="check" /></span>Переключать мониторы ({{ monitorCount }})</label>
              <label v-if="opusAvailable" class="check-option"><span class="checkbox"><input v-model="wantAudio" name="audio" type="checkbox"><SolarIcon name="check" /></span>Звук воспроизведения ПК</label>
              <p v-if="wantAudio" class="small-note">Будет слышен звук всех приложений на основном аудиовыходе.</p>
              <p v-if="!opusAvailable" class="small-note">Для звука нужен браузер с Opus.</p>
            </template>
            <p v-if="selectedRights.length || multi || wantAudio" class="small-note">Для этих прав потребуется подтверждение в трее Windows.</p>
            <button type="button" data-page="connection" @click="open('connection')"><SolarIcon name="link" />Дополнительно</button>
          </template>
          <template v-else>
            <p class="session-label">{{ currentDevice?.name }} · {{ scope === 'control' ? 'Управление' : 'Только просмотр' }}</p>
            <label v-if="monitors">Монитор сеанса
              <SelectControl name="monitor" :model-value="String(monitor)" :disabled="!playing" @update:model-value="switchMonitor">
                <option v-for="n in monitors" :key="n" :value="String(n - 1)">Монитор {{ n }}</option>
              </SelectControl>
            </label>
            <div class="menu-list">
              <template v-if="scope === 'control'">
                <button type="button" data-page="keyboard" :disabled="!control" @click="open('keyboard')"><SolarIcon name="keyboard" />Клавиатура</button>
                <button type="button" data-page="pointer" :disabled="!control" @click="open('pointer')"><SolarIcon name="mouse" />Указатель</button>
                <p v-if="!control" class="small-note">{{ busyMessage }}</p>
                <button v-if="requested.list" type="button" data-page="files" :disabled="!queue || !dataActive" @click="open('files')">
                  <SolarIcon name="file-check" />Файлы
                </button>
                <button v-if="requested.clipboard" type="button" data-page="clipboard" :disabled="!data || !dataActive" @click="open('clipboard')">
                  <SolarIcon name="copy" />Буфер обмена
                </button>
                <p v-if="(requested.list || requested.clipboard) && !data" class="small-note">Ожидаем канал данных…</p>
                <p v-else-if="!requested.list && dataSupported" class="small-note">Для файлов включите список и нужные права в меню до подключения.</p>
              </template>
              <template v-if="wantAudio">
                <p v-if="playback.unavailable.value" role="status" class="small-note">Нет доступа к звуку ПК. Проверьте устройство воспроизведения Windows перед следующим подключением.</p>
                <button v-else type="button" data-audio :disabled="!dataActive || !playback.stream.value" @click="playback.toggle">
                  <svg class="sound-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M3 9H7L13 4V20L7 15H3Z" />
                    <path v-if="playback.muted.value" d="M16 9L22 15M22 9L16 15" />
                    <path v-else d="M16 8Q20 12 16 16M19 5Q26 12 19 19" />
                  </svg>
                  {{ playback.muted.value ? 'Включить звук ПК' : 'Выключить звук ПК' }}
                </button>
              </template>
              <button v-if="zoomed" type="button" @click="remote?.resetZoom(); dismiss()"><SolarIcon name="refresh" />Сбросить масштаб</button>
              <button v-if="playing" type="button" :disabled="snapshotBusy" aria-label="Сохранить снимок рабочего стола" @click="saveFrame"><SolarIcon name="camera" />Сохранить снимок</button>
              <button v-if="fullscreenSupported" type="button" :disabled="fullscreenBusy" @click="toggleFullscreen()">
                <SolarIcon :name="fullscreen ? 'minimize' : 'maximize'" />{{ fullscreen ? 'Вернуться в окно' : 'Полноэкранный режим' }}
              </button>
              <button type="button" data-page="connection" @click="open('connection')"><SolarIcon name="link" />Параметры подключения</button>
              <button type="button" data-page="appearance" @click="open('appearance')"><SolarIcon name="settings" />Оформление</button>
              <button v-if="phase === 'active' || phase === 'recovering'" type="button" data-page="stats" @click="open('stats')"><SolarIcon name="chart" />Статистика соединения</button>
            </div>
            <p v-if="fullscreenError" role="status" class="error">{{ fullscreenError }}</p>
          </template>
          <button v-if="phase" type="button" class="end-session" aria-label="Завершить сеанс" @click="end()"><SolarIcon name="stop" />Завершить сеанс</button>
        </template>
        <AppearanceSettings v-else-if="page === 'appearance'" />
        <ConnectionSettings v-else-if="page === 'connection'" :live="!!phase" :supported="!currentDevice || mediaSupported"
          :effective="effective" :buffer-rejected="bufferRejected" />
        <ViewerStats v-else-if="page === 'stats' && phase" :phase="phase" :stats="stats" />
        <RemoteFiles v-else-if="page === 'files' && data && queue" v-model="folder" :start-transfers="startTransfers" :peer="data" :queue="queue" :active="dataActive" />
        <RemoteClipboard v-else-if="page === 'clipboard' && data && data.rights.clipboard" :peer="data" :queue="queue" :active="dataActive" @files="open('files')" />
        <RemoteKeyboard v-else-if="page === 'keyboard' && control && keyboard" :version="keyboard" @input="session?.send($event)" />
        <template v-else-if="page === 'pointer' && control">
          <label>Касания
            <SelectControl v-model="pointerMode">
              <option value="direct">Прямое управление</option><option value="trackpad">Тачпад</option>
            </SelectControl>
          </label>
          <p>{{ pointerMode === 'direct' ? 'Коснитесь нужной точки. Для перетаскивания ведите палец по экрану.' : 'Ведите палец, чтобы переместить курсор. Касание нажимает в точке курсора. Два пальца прокручивают при обычном масштабе.' }}</p>
          <p>Долгое касание — правый клик. Двумя пальцами можно увеличивать и сдвигать экран.</p>
          <div class="actions">
            <button type="button" @click="remote?.click(0)">Клик</button>
            <button type="button" @click="remote?.click(0); remote?.click(0)">Двойной клик</button>
            <button type="button" @click="remote?.click(2)">Правый клик</button>
            <button v-if="pointerMode === 'trackpad'" type="button" @click="prepareDrag">Перетащить касанием</button>
            <IconButton icon="up" label="Прокрутить вверх" @click="remote?.scroll(1)" />
            <IconButton icon="down" label="Прокрутить вниз" @click="remote?.scroll(-1)" />
          </div>
        </template>
      </div>
    </dialog>
  </section>
</template>
