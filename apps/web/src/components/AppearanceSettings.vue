<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef } from 'vue'
import ThemeSetting from './ThemeSetting.vue'
import SelectControl from './SelectControl.vue'
import SolarIcon from './SolarIcon.vue'

const root = document.documentElement
const appearance = shallowRef({ ...root.dataset })
const value = ref(appearance.value.accent || '#4057cf')
const editing = ref(false)
const normalized = computed(() => {
  const raw = value.value.trim().replace(/^#/, '')
  return /^(?:[0-9a-f]{3}|[0-9a-f]{6})$/i.test(raw)
    ? '#' + (raw.length === 3 ? [...raw].map(c => c + c).join('') : raw).toLowerCase() : ''
})
const adjusted = computed(() => !!appearance.value.accent &&
  (appearance.value.accent !== appearance.value.ink || appearance.value.accent !== appearance.value.fill))
const colors = [
  ['Синий', '#4057cf'], ['Фиолетовый', '#8854d8'], ['Малиновый', '#c83572'],
  ['Янтарный', '#d97706'], ['Зелёный', '#008b63'], ['Бирюзовый', '#00869d'],
] as const
function sync() {
  appearance.value = { ...root.dataset }
  if (!editing.value) value.value = appearance.value.accent || '#4057cf'
}
const observer = new MutationObserver(sync)
observer.observe(root, { attributes: true, attributeFilter: ['data-palette', 'data-density', 'data-accent'] })
onBeforeUnmount(() => observer.disconnect())

function apply(changes: { density?: string; accent?: string }) {
  const { density, accent } = root.dataset
  window.dispatchEvent(new CustomEvent('remotedesk-appearance', { detail: { density, accent, ...changes } }))
  sync()
}
function choose(accent: string) {
  editing.value = false
  apply({ accent })
}
function typeColor() {
  editing.value = true
  if (normalized.value) apply({ accent: normalized.value })
}
function commit() {
  editing.value = false
  if (normalized.value) choose(normalized.value)
}
function reset() {
  editing.value = false
  window.dispatchEvent(new CustomEvent('remotedesk-theme', { detail: 'system' }))
  apply({ density: 'normal', accent: '' })
}
</script>

<template>
  <div class="appearance-settings">
    <ThemeSetting />
    <label class="theme-setting">Плотность
      <SelectControl name="density" :model-value="appearance.density ?? 'normal'" @update:model-value="apply({ density: $event })">
        <option value="compact">Компактная</option>
        <option value="normal">Обычная</option>
        <option value="roomy">Свободная</option>
      </SelectControl>
    </label>
    <fieldset class="accent-settings">
      <legend>Акцентный цвет</legend>
      <div class="swatches">
        <button v-for="[name, color] in colors" :key="color" type="button" :aria-pressed="appearance.accent === color"
          :aria-label="name" :title="name" @click="choose(color)">
          <span :style="{ backgroundColor: color }" />
        </button>
      </div>
      <div class="color-picker">
        <input type="color" aria-label="Выбрать цвет" :value="appearance.accent || '#4057cf'" @input="choose(($event.target as HTMLInputElement).value)">
        <label><span class="sr-only">Цвет HEX</span>
          <input v-model="value" name="accent" autocomplete="off" autocorrect="off" spellcheck="false" maxlength="7" placeholder="#4057CF"
            :aria-invalid="!normalized" @input="typeColor" @blur="commit" @keydown.enter.prevent="commit">
        </label>
        <button type="button" @click="choose('')">Стандартный</button>
      </div>
      <p v-if="!normalized" class="error" role="alert">Введите 3 или 6 знаков HEX, например #2A8C72.</p>
      <div class="accent-sample" aria-label="Предпросмотр цвета">
        <span>Пример текста</span><strong><SolarIcon name="check" />Кнопка</strong>
      </div>
      <div class="small-note contrast-note" role="status">
        <p>Контраст текста {{ appearance.inkContrast }}:1 · на кнопке {{ appearance.buttonContrast }}:1</p>
        <p v-if="adjusted">Для читаемости подобраны оттенки <code>{{ appearance.ink }}</code> для текста и <code>{{ appearance.fill }}</code> для кнопки.</p>
      </div>
    </fieldset>
    <p v-if="appearance.storage === 'temporary'" class="small-note">Хранилище недоступно. Настройки действуют в этой вкладке.</p>
    <button type="button" class="reset-appearance" @click="reset"><SolarIcon name="refresh" />Сбросить оформление</button>
  </div>
</template>
