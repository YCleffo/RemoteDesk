<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useIdentityStore } from './identity'
import { useStatusStore } from './store'
import { parseView } from './viewer'
import { isNativeShell } from './client-mode'
import NetworkProbe from './components/NetworkProbe.vue'
import LocalDataTools from './components/LocalDataTools.vue'
import DeviceProbe from './components/DeviceProbe.vue'
import ViewerPanel from './components/ViewerPanel.vue'
import InstallAction from './components/InstallAction.vue'

const nativeShell = isNativeShell(window.location.search)
const store = useIdentityStore()
const status = useStatusStore()
const email = ref('')
const password = ref('')
const register = ref(false)
const submitting = ref(false)
const main = ref<HTMLElement | null>(null)
const now = ref(Date.now())
const online = ref(navigator.onLine)
const view = ref(parseView(window.location.hash))
const selectedDevice = ref('')
watch([() => store.account?.id, () => store.devices], ([account, devices], [previous]) => {
  if (!account || account !== previous || !devices.some(device => device.id === selectedDevice.value && !device.revoked)) selectedDevice.value = ''
})
const viewerSession = ref(false)
function onViewerSession(active: boolean) {
  viewerSession.value = active
  if (!active && !online.value) onOffline()
  else if (!active && online.value) void refresh()
}
function inspectDevice(id: string) {
  if (!apiAvailable.value || !store.account || !store.devices.some(d => d.id === id && !d.revoked)) return
  selectedDevice.value = id
  window.location.hash = '#viewer'
}
const revalidating = ref(true)
const apiAvailable = computed(() => online.value && !revalidating.value && !status.loading && status.status !== null)
const apiLabel = computed(() => !online.value ? 'Нет сети' : (status.loading || revalidating.value) ? 'Проверка API' : apiAvailable.value ? 'API доступен' : 'API недоступен')
const workspaceVisible = computed(() => !!store.account && store.initialized && !submitting.value && (online.value || (viewerSession.value && view.value === 'viewer')))
const canAuthenticate = computed(() => apiAvailable.value && store.initialized && !store.busy && !submitting.value)
watch(workspaceVisible, (visible) => {
  if (visible) { email.value = ''; password.value = ''; register.value = false }
  main.value?.focus()
}, { flush: 'post' })
const headings = { devices: 'Устройства', viewer: 'Просмотр', diagnostics: 'Диагностика' }
const subtitles = {
  devices: 'Подключение и разрешения для ваших компьютеров.',
  viewer: 'Просмотр экрана и управление с подтверждением на Windows.',
  diagnostics: 'Проверка API, WebRTC и связи с агентом.',
}
let timer: ReturnType<typeof setInterval> | undefined
function onHash() { view.value = parseView(window.location.hash) }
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
function date(value: string) { return new Date(value).toLocaleString('ru-RU') }
function active(expiresAt: string) { return Date.parse(expiresAt) > now.value }
</script>

<template>
  <div class="shell">
    <a class="skip-link" href="#main-content" @click.prevent="main?.focus()">К содержимому</a>
    <header v-show="workspaceVisible" class="app-header">
      <a class="brand" href="#devices">
        <span class="brand-icon"><svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M12 17v4M8 21h8"/></svg></span>
        RemoteDesk
      </a>
      <div class="header-tools">
        <span class="tag" role="status"><span class="dot" :class="{ready: apiAvailable}" aria-hidden="true"></span>{{ apiLabel }}</span>
        <span v-if="nativeShell" class="tag">Windows</span><InstallAction v-else />
      </div>
    </header>
    <main v-if="!workspaceVisible" id="main-content" ref="main" class="auth-main" tabindex="-1">
      <section class="empty auth-panel" aria-labelledby="auth-title">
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
            <button type="button" :disabled="submitting" @click="register = !register; password = ''">{{ register ? 'Ко входу' : 'Регистрация' }}</button>
          </div>
        </form>
      </section>
    </main>
    <div v-else class="shell-body">
      <nav class="navigation" aria-label="Основная навигация">
        <a href="#devices" :aria-current="view === 'devices' ? 'page' : undefined"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M12 17v4M8 21h8"/></svg>Устройства</a>
        <a href="#viewer" :aria-current="view === 'viewer' ? 'page' : undefined"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="m10 9 5 3-5 3Z"/></svg>Просмотр</a>
        <a href="#diagnostics" :aria-current="view === 'diagnostics' ? 'page' : undefined"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><path d="M3 12h4l3-7 4 14 3-7h4"/></svg>Диагностика</a>
      </nav>
      <main id="main-content" ref="main" class="content" tabindex="-1">
        <div class="page-heading"><h1>{{ headings[view] }}</h1><p>{{ subtitles[view] }}</p></div>
        <div v-if="!online" class="notice" role="status">Нет сети. Для доступа к аккаунту требуется подключение к серверу.</div>
        <div v-else-if="!apiAvailable && !status.loading && !revalidating" class="notice" role="status">Сервер не подтвердил доступность. <button type="button" :disabled="store.busy" @click="refresh">Повторить</button></div>
        <p v-if="online && store.error" role="alert" class="error">{{ store.error }}</p>
        <ViewerPanel v-if="view === 'viewer'" v-model:selected="selectedDevice" :signed-in="!!store.account" :online="online" :api-available="apiAvailable" :desktop-available="status.status?.remoteAccess === true" :devices="store.devices" :loading="store.busy || status.loading || revalidating" @session="onViewerSession" @refresh="refresh" />
        <template v-else-if="view === 'diagnostics'">
          <div class="status"><span>{{ apiLabel }}</span><button type="button" :disabled="!online || status.loading || store.busy" @click="refresh">Обновить</button></div>
          <NetworkProbe />
          <LocalDataTools />
          <DeviceProbe v-if="online && apiAvailable && store.account" v-model:selected="selectedDevice" />
        </template>
        <p v-else-if="online && revalidating" role="status">Проверка подключения…</p>
        <template v-else-if="online && apiAvailable && store.account">
            <div class="status"><span class="account-label">{{ store.account.email }}</span><div class="actions"><button type="button" :disabled="store.busy || status.loading" @click="refresh">Обновить</button><button type="button" :disabled="store.busy" @click="store.logout()">Выйти</button></div></div>
            <section class="empty" aria-labelledby="devices-title">
              <div class="toolbar"><h2 id="devices-title">Мои устройства</h2><button class="primary" :disabled="store.busy" @click="store.generateEnrollment()">Код привязки</button></div>
              <div v-if="store.enrollment" class="code">
                <p v-if="active(store.enrollment.expiresAt)">Одноразовый код (до {{ date(store.enrollment.expiresAt) }}). Вводите только на своём устройстве. Для привязки используйте CLI агента.</p>
                <p v-else>Код истёк.</p>
                <code v-if="active(store.enrollment.expiresAt)">{{ store.enrollment.code }}</code>
                <button :disabled="store.busy" @click="store.cancelEnrollment()">Отменить код</button>
              </div>
              <p v-if="!store.devices.length">Нет зарегистрированных устройств. Создайте код привязки, чтобы добавить свой компьютер.</p>
              <article v-for="device in store.devices" :key="device.id" class="device">
                <div><strong>{{ device.name }}</strong><p>{{ device.revoked ? 'Доступ отозван' : device.online ? 'Агент был в сети при обновлении' : 'Зарегистрировано' }} · {{ date(device.createdAt) }}</p></div>
                <div v-if="!device.revoked" class="actions">
                  <button :disabled="store.busy" @click="inspectDevice(device.id)">Открыть рабочий стол</button>
                  <button :disabled="store.busy" @click="revokeDevice(device.id)">Отозвать</button>
                </div>
              </article>
            </section>
            <section class="empty" aria-labelledby="grants-title">
              <h2 id="grants-title">Разрешения на подключение</h2>
              <p>Разрешение на рабочий стол требует подтверждения на компьютере. Отзыв прекращает и уже открытый сеанс.</p>
              <p v-if="!store.grants.length">Нет разрешений.</p>
              <article v-for="grant in store.grants" :key="grant.id" class="device">
                <div><strong>{{ store.devices.find(d => d.id === grant.deviceId)?.name ?? grant.deviceId }}</strong><p>{{ grant.kind === 'desktop' ? 'Рабочий стол' : 'Диагностика' }} · {{ grant.scope === 'view' ? 'Просмотр' : 'Управление' }} · {{ grant.active && active(grant.expiresAt) ? 'Действует' : 'Не действует' }} · {{ date(grant.expiresAt) }}</p></div>
                <button v-if="grant.active && active(grant.expiresAt)" :disabled="store.busy" @click="store.revokeGrant(grant.id)">Отозвать</button>
              </article>
            </section>
        </template>
      </main>
    </div>
  </div>
</template>
