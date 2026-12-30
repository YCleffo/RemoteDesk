<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useIdentityStore } from './identity'
import { rights, rightNames } from './desktop-data'
import { useStatusStore } from './store'
import { parseView } from './viewer'
import { isNativeShell } from './client-mode'
import NetworkProbe from './components/NetworkProbe.vue'
import LocalDataTools from './components/LocalDataTools.vue'
import DeviceProbe from './components/DeviceProbe.vue'
import ViewerPanel from './components/ViewerPanel.vue'
import ThemeSetting from './components/ThemeSetting.vue'
import AppearanceSettings from './components/AppearanceSettings.vue'
import ConnectionSettings from './components/ConnectionSettings.vue'
import InstallAction from './components/InstallAction.vue'
import IconButton from './components/IconButton.vue'
import SolarIcon from './components/SolarIcon.vue'
import Disclosure from './components/Disclosure.vue'

const nativeShell = isNativeShell(window.location.search)
const store = useIdentityStore()
const status = useStatusStore()
const email = ref('')
const password = ref('')
const register = ref(false)
watch(() => status.registrationEnabled, (enabled) => {
  if (!enabled && register.value) { register.value = false; password.value = '' }
})
const submitting = ref(false)
const main = ref<HTMLElement | null>(null)
const profile = ref<HTMLDialogElement | null>(null)
const profileTitles = { account: 'Аккаунт', appearance: 'Оформление', connection: 'Подключение' }
type ProfilePage = keyof typeof profileTitles
const profilePage = ref<ProfilePage>('account')
async function showProfile(next: ProfilePage = 'account') {
  const previous = profilePage.value
  profilePage.value = next
  await nextTick()
  const el = profile.value
  if (!el) return
  const opening = !el.open
  if (opening) el.showModal()
  el.scrollTop = 0
  const back = next === 'account' && !opening ? el.querySelector<HTMLElement>('[data-settings="' + previous + '"]') : null
  ;(back ?? el.querySelector<HTMLElement>('button[autofocus]'))?.focus({ preventScroll: true })
}
const now = ref(Date.now())
const online = ref(navigator.onLine)
function readLocalProof() {
  const fragment = window.location.hash
  if (!fragment.startsWith('#devices?local=')) return ''
  const value = fragment.slice('#devices?local='.length)
  window.history.replaceState(null, '', '#devices')
  return /^[\w-]{43}$/.test(value) ? value : ''
}
const localProof = ref(readLocalProof())
const locatingLocal = ref(false)
const view = ref(parseView(window.location.hash))
const selectedDevice = ref('')
const probeDevice = ref('')
const localDevice = computed(() => store.devices.find(device => device.local && !device.revoked))
const activeDevices = computed(() => store.devices.filter(device => !device.revoked))
const oldDevices = computed(() => store.devices.filter(device => device.revoked))
const activeGrants = computed(() => store.grants.filter(grant => grant.active && active(grant.expiresAt)))
const history = computed(() => store.grants.filter(grant => !grant.active || !active(grant.expiresAt)))
watch([localProof, () => store.account?.id, () => store.busy, online], async ([proof, account, busy, connected]) => {
  if (!proof || !account || busy || !connected) return
  locatingLocal.value = true
  localProof.value = ''
  try { await store.markBrowser(proof) } finally { locatingLocal.value = false }
})
watch([() => store.account?.id, () => store.devices], ([account, devices], [previous]) => {
  if (!account || account !== previous || !devices.some(device => device.id === selectedDevice.value && !device.revoked && !device.local)) selectedDevice.value = ''
})
const viewerSession = ref(false)
function onViewerSession(active: boolean) {
  viewerSession.value = active
  if (!active && !online.value) onOffline()
  else if (!active && online.value) void refresh()
}
function inspectDevice(id: string) {
  if (!apiAvailable.value || !store.account || localProof.value || locatingLocal.value || !store.devices.some(d => d.id === id && !d.revoked && !d.local && d.online !== false)) return
  selectedDevice.value = id
  window.location.hash = '#viewer'
}
const revalidating = ref(true)
const apiAvailable = computed(() => online.value && !revalidating.value && !status.loading && status.status !== null)
const apiLabel = computed(() => !online.value ? 'Нет сети' : (status.loading || revalidating.value) ? 'Проверяем связь…' : apiAvailable.value ? 'Сервер на связи' : 'Сервер недоступен')
const workspaceVisible = computed(() => !!store.account && store.initialized && !submitting.value && (online.value || (viewerSession.value && view.value === 'viewer')))
const canAuthenticate = computed(() => apiAvailable.value && store.initialized && !store.busy && !submitting.value)
watch(workspaceVisible, (visible) => {
  if (visible) { email.value = ''; password.value = ''; register.value = false }
  else profile.value?.close()
})
const headings = { devices: 'Устройства', viewer: 'Просмотр', diagnostics: 'Диагностика' }
let timer: ReturnType<typeof setInterval> | undefined
function onHash() {
  const proof = readLocalProof()
  if (proof) localProof.value = proof
  view.value = parseView(window.location.hash)
}
let networkEpoch = 0
let refreshPending = false
let refreshing = false
function onOffline() {
  networkEpoch++
  online.value = false
  revalidating.value = true
  refreshPending = false
  if (viewerSession.value && view.value === 'viewer') return
  password.value = ''
  email.value = ''
  status.status = null
  store.clear()
  store.initialized = false
}
async function refresh() {
  if (!online.value) return
  revalidating.value = true
  refreshPending = true
  if (refreshing || store.busy || status.loading) return
  refreshing = true
  refreshPending = false
  const epoch = networkEpoch
  try {
    await Promise.all([status.refresh(), store.init()])
  } finally {
    refreshing = false
    if (!online.value) {
      store.clear()
      status.status = null
    } else if (epoch === networkEpoch && !refreshPending) {
      if (store.error) store.clear()
      revalidating.value = false
    } else {
      void refresh()
    }
  }
}
watch([() => store.busy, () => status.loading], ([identityBusy, statusBusy]) => {
  if (identityBusy || statusBusy) return
  if (!online.value) { store.clear(); status.status = null; return }
  if (refreshPending && !refreshing) void refresh()
})
function onOnline() {
  online.value = true
  if (!viewerSession.value) void refresh()
}
onMounted(() => {
  window.addEventListener('hashchange', onHash)
  window.addEventListener('online', onOnline)
  window.addEventListener('offline', onOffline)
  void refresh()
  timer = setInterval(() => { now.value = Date.now() }, 1000)
})
onUnmounted(() => {
  window.removeEventListener('hashchange', onHash)
  window.removeEventListener('online', onOnline)
  window.removeEventListener('offline', onOffline)
  if (timer !== undefined) clearInterval(timer)
})
async function submit() {
  if (!canAuthenticate.value) return
  const secret = password.value
  password.value = ''
  submitting.value = true
  try {
    await store.authenticate(register.value, email.value, secret)
  } finally { submitting.value = false }
}
function revokeDevice(id: string) {
  if (window.confirm('Отозвать устройство и все его разрешения?')) void store.revokeDevice(id)
}
function deleteDevice(id: string) {
  if (window.confirm('Удалить отозванное устройство вместе с его историей?')) void store.deleteRevokedDevice(id)
}
function logout() {
  profile.value?.close()
  void store.logout()
}
function deviceName(id: string) { return store.devices.find(device => device.id === id)?.name ?? 'Устройство удалено' }
function date(value: string) { return new Date(value).toLocaleString('ru-RU') }
function active(expiresAt: string) { return Date.parse(expiresAt) > now.value }
</script>

<template>
  <div class="shell" :class="{ 'shell-in-session': viewerSession }">
    <a v-show="!viewerSession" class="skip-link" href="#main-content" @click.prevent="main?.focus({ preventScroll: true })">К содержимому</a>
    <header v-show="workspaceVisible && !viewerSession" class="app-header">
      <a class="brand" href="#devices" aria-label="RemoteDesk">
        <span class="brand-icon"><SolarIcon name="monitor" /></span><span class="brand-name">RemoteDesk</span>
      </a>
      <nav v-if="workspaceVisible" class="navigation" aria-label="Основная навигация">
        <a href="#devices" :aria-current="view === 'devices' ? 'page' : undefined" aria-label="Устройства" title="Устройства"><SolarIcon name="monitor" /><span class="nav-label">Устройства</span></a>
        <a href="#viewer" :aria-current="view === 'viewer' ? 'page' : undefined" aria-label="Просмотр" title="Просмотр"><SolarIcon name="viewer" /><span class="nav-label">Просмотр</span></a>
        <a href="#diagnostics" :aria-current="view === 'diagnostics' ? 'page' : undefined" aria-label="Диагностика" title="Диагностика"><SolarIcon name="diagnostics" /><span class="nav-label">Диагностика</span></a>
      </nav>
      <div class="header-tools">
        <span class="server-indicator" :title="apiLabel" role="status"><span class="dot" :class="{ready: apiAvailable}" aria-hidden="true"></span><span class="sr-only">{{ apiLabel }}</span></span>
        <IconButton icon="refresh" label="Обновить" :disabled="!online || store.busy || status.loading || revalidating" @click="refresh" />
        <IconButton icon="profile" label="Открыть профиль" aria-haspopup="dialog" @click="showProfile()" />
      </div>
    </header>
    <dialog ref="profile" class="profile-dialog" :data-profile="profilePage" aria-labelledby="profile-title" @close="profilePage = 'account'" @click.self="profile?.close()">
      <div class="profile-content">
        <div class="panel-heading">
          <IconButton v-if="profilePage !== 'account'" icon="chevron" label="Назад в профиль" @click="showProfile()" />
          <h2 id="profile-title">{{ profileTitles[profilePage] }}</h2>
          <IconButton icon="close" label="Закрыть профиль" autofocus @click="profile?.close()" />
        </div>
        <AppearanceSettings v-if="profilePage === 'appearance'" />
        <ConnectionSettings v-else-if="profilePage === 'connection'" />
        <template v-else>
        <p class="account-label">{{ store.account?.email }}</p>
        <div class="menu-list">
          <button type="button" data-settings="appearance" @click="showProfile('appearance')"><SolarIcon name="settings" />Оформление</button>
          <button type="button" data-settings="connection" @click="showProfile('connection')"><SolarIcon name="link" />Подключение</button>
        </div>
        <div class="actions">
          <button type="button" :disabled="store.busy" @click="logout"><SolarIcon name="logout" />Выйти</button>
          <InstallAction v-if="!nativeShell" />
        </div>
        <p class="small-note"><a href="https://icon-sets.iconify.design/solar/" target="_blank" rel="noopener noreferrer">Иконки Solar — 480 Design</a> · <a href="https://creativecommons.org/licenses/by/4.0/" target="_blank" rel="noopener noreferrer">CC BY 4.0</a></p>
        </template>
      </div>
    </dialog>
    <main v-if="!workspaceVisible" id="main-content" ref="main" class="auth-main" tabindex="-1">
      <section class="auth-panel" aria-labelledby="auth-title">
        <div class="page-heading">
          <h1 id="auth-title">{{ register ? 'Создать аккаунт' : 'Вход в RemoteDesk' }}</h1>
          <p>Подключение к своим компьютерам.</p>
        </div>
        <p v-if="!online" class="notice" role="status">Нет сети. Подключитесь к интернету или локальной сети, чтобы войти.</p>
        <p v-else-if="revalidating" role="status">Проверяем сеанс…</p>
        <div v-else-if="!apiAvailable" class="notice" role="status">
          Сервер недоступен. <button type="button" :disabled="store.busy" @click="refresh">Повторить</button>
        </div>
        <p v-if="online && store.error" role="alert" class="error">{{ store.error }}</p>
        <form @submit.prevent="submit">
          <label>Электронная почта<input v-model="email" type="email" autocomplete="username" required maxlength="254"></label>
          <label>Пароль<input v-model="password" type="password" :autocomplete="register ? 'new-password' : 'current-password'" required :minlength="register ? 12 : 1"></label>
          <div class="auth-actions">
            <button type="submit" class="primary" :disabled="!canAuthenticate">{{ submitting ? (register ? 'Создаём…' : 'Входим…') : (register ? 'Создать аккаунт' : 'Войти') }}</button>
            <button v-if="status.registrationEnabled" type="button" :disabled="submitting" @click="register = !register; password = ''">{{ register ? 'Ко входу' : 'Регистрация' }}</button>
          </div>
        </form>
      </section>
      <ThemeSetting />
    </main>
    <div v-else class="shell-body">
      <main id="main-content" ref="main" class="content" tabindex="-1">
        <h1 v-show="!viewerSession" class="sr-only">{{ headings[view] }}</h1>
        <div v-if="!viewerSession && !online" class="notice" role="status">Нет сети. Для доступа к аккаунту требуется подключение к серверу.</div>
        <div v-else-if="!viewerSession && !apiAvailable && !status.loading && !revalidating" class="notice" role="status">Сервер не подтвердил доступность. <button type="button" :disabled="store.busy" @click="refresh">Повторить</button></div>
        <p v-if="!viewerSession && online && store.error" role="alert" class="error">{{ store.error }}</p>
        <p v-if="!viewerSession && store.localError" class="notice" role="status">{{ store.localError }}</p>
        <ViewerPanel v-if="view === 'viewer'" v-model:selected="selectedDevice" :signed-in="!!store.account" :online="online" :api-available="apiAvailable" :desktop-available="status.status?.remoteAccess === true" :devices="store.devices" :loading="store.busy || status.loading || revalidating || locatingLocal || !!localProof" @session="onViewerSession" />
        <template v-else-if="view === 'diagnostics'">
          <section class="connection-status" aria-label="Состояние подключения">
            <p><span class="dot" :class="{ready: apiAvailable}" aria-hidden="true"></span><strong>{{ apiLabel }}</strong><span> · {{ activeDevices.filter(d => d.online).length }} из {{ activeDevices.length }} компьютеров в сети</span></p>
            <p v-if="localDevice">Этот компьютер — {{ localDevice.name }}</p>
          </section>
          <NetworkProbe />
          <DeviceProbe v-if="online && apiAvailable && store.account" v-model:selected="probeDevice" />
          <LocalDataTools />
        </template>
        <p v-else-if="online && revalidating" role="status">Проверка подключения…</p>
        <template v-else-if="online && apiAvailable && store.account">
            <section class="device-list" aria-labelledby="devices-title">
              <div class="toolbar"><h2 id="devices-title">Мои компьютеры</h2><IconButton class="primary" icon="add" label="Код привязки" :disabled="store.busy" @click="store.generateEnrollment()" /></div>
              <div v-if="store.enrollment" class="code">
                <p v-if="active(store.enrollment.expiresAt)">Одноразовый код (до {{ date(store.enrollment.expiresAt) }}). Вводите только на своём устройстве. Для привязки используйте CLI агента.</p>
                <p v-else>Код истёк.</p>
                <code v-if="active(store.enrollment.expiresAt)">{{ store.enrollment.code }}</code>
                <IconButton icon="close" label="Отменить код" :disabled="store.busy" @click="store.cancelEnrollment()" />
              </div>
              <p v-if="!activeDevices.length">Пока нет привязанных компьютеров. Для первого компьютера создайте код привязки.</p>
              <article v-for="device in activeDevices" :key="device.id" class="device" :class="{ 'local-device': device.local }">
                <div class="device-summary"><span class="device-icon"><SolarIcon name="monitor" /></span><div><strong>{{ device.name }}</strong> <span v-if="device.local" class="tag">Этот компьютер</span>
                  <p><span class="dot" :class="{ready: device.online}" aria-hidden="true"></span>{{ device.online === false ? 'Не в сети' : device.online ? 'В сети' : 'Статус неизвестен' }}<template v-if="device.local"> · подключение к себе недоступно</template></p></div>
                </div>
                <div class="actions">
                  <IconButton v-if="!device.local" icon="viewer" label="Открыть рабочий стол" :disabled="store.busy || locatingLocal || !!localProof || device.online === false" @click="inspectDevice(device.id)" />
                  <IconButton icon="shield" label="Отозвать доступ" :disabled="store.busy" @click="revokeDevice(device.id)" />
                </div>
              </article>
              <p v-if="activeDevices.length && !localDevice && !locatingLocal" class="small-note">Чтобы отметить этот ПК, откройте сайт через RemoteDesk рядом с часами.</p>
            </section>
            <section v-if="activeGrants.length" class="device-list" aria-label="Активные разрешения">
              <h2>Активные разрешения</h2>
              <article v-for="grant in activeGrants" :key="grant.id" class="device">
                <div><strong>{{ deviceName(grant.deviceId) }}</strong><p>{{ grant.kind === 'diagnostic' ? 'Диагностика' : grant.scope === 'view' ? 'Просмотр' : 'Управление' }} · до {{ date(grant.expiresAt) }}</p>
                  <p v-if="grant.monitors">Доступно мониторов · {{ grant.monitors }}</p>
                  <p v-if="grant.audio">Звук воспроизведения ПК</p>
                  <p v-if="grant.data && rights.some(key => grant.data?.[key])">{{ rights.filter(key => grant.data?.[key]).map(key => rightNames[key]).join(' · ') }}</p>
                </div>
                <IconButton icon="shield" label="Отозвать разрешение" :disabled="store.busy" @click="store.revokeGrant(grant.id)" />
              </article>
            </section>
            <Disclosure v-if="history.length" class="workspace-row history" icon="viewer" :label="`Завершённые подключения (${history.length})`">
              <article v-for="grant in history" :key="grant.id" class="device">
                <div><strong>{{ deviceName(grant.deviceId) }}</strong><p>{{ grant.kind === 'diagnostic' ? 'Диагностика' : grant.scope === 'view' ? 'Просмотр' : 'Управление' }} · {{ date(grant.createdAt ?? grant.expiresAt) }}</p></div>
                <IconButton icon="trash" label="Убрать из истории" :disabled="store.busy" @click="store.hideGrant(grant.id)" />
              </article>
            </Disclosure>
            <Disclosure v-if="oldDevices.length" class="workspace-row retired-devices" icon="shield" :label="`Отозванные устройства (${oldDevices.length})`">
              <article v-for="device in oldDevices" :key="device.id" class="device"><div><strong>{{ device.name }}</strong><p>Доступ отозван</p></div><IconButton icon="trash" label="Удалить устройство" :disabled="store.busy" @click="deleteDevice(device.id)" /></article>
            </Disclosure>
        </template>
      </main>
    </div>
  </div>
</template>
