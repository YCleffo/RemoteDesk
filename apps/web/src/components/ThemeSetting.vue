<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import SelectControl from './SelectControl.vue'

const root = document.documentElement
const preference = ref(root.dataset.theme ?? 'system')
const observer = new MutationObserver(() => { preference.value = root.dataset.theme ?? 'system' })
observer.observe(root, { attributes: true, attributeFilter: ['data-theme'] })
onBeforeUnmount(() => observer.disconnect())
watch(preference, choice => {
  if (choice !== root.dataset.theme) window.dispatchEvent(new CustomEvent('remotedesk-theme', { detail: choice }))
})
</script>

<template>
  <label class="theme-setting">Тема
    <SelectControl v-model="preference">
      <option value="system">Системная</option>
      <option value="light">Светлая</option>
      <option value="dark">Тёмная</option>
    </SelectControl>
  </label>
</template>
