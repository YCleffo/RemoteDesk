<script setup lang="ts">
import { onMounted, onUnmounted, shallowRef, ref } from 'vue'
import type { InstallPrompt } from '../pwa'
import SolarIcon from './SolarIcon.vue'
const pending = shallowRef<InstallPrompt | null>(null)
const busy = ref(false)
const message = ref('')
function available(event: Event) {
  event.preventDefault()
  pending.value = event as InstallPrompt
}
function installed() { pending.value = null; message.value = 'Приложение установлено.' }
onMounted(() => {
  window.addEventListener('beforeinstallprompt', available)
  window.addEventListener('appinstalled', installed)
})
onUnmounted(() => {
  window.removeEventListener('beforeinstallprompt', available)
  window.removeEventListener('appinstalled', installed)
  pending.value = null
})
async function install() {
  const event = pending.value
  if (!event || busy.value) return
  pending.value = null
  busy.value = true
  try {
    await event.prompt()
    const choice = await event.userChoice
    message.value = choice.outcome === 'accepted' ? 'Запрос установки принят браузером.' : 'Установка отменена.'
  } catch {
    message.value = 'Не удалось открыть установку. Используйте меню браузера.'
  } finally { busy.value = false }
}
</script>
<template>
  <div class="install-action">
    <button v-if="pending || busy" type="button" :disabled="busy" @click="install"><SolarIcon name="download" />Установить</button>
    <span v-if="message" role="status">{{ message }}</span>
  </div>
</template>
