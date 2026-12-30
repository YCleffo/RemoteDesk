<script setup lang="ts">
import { computed } from 'vue'
import { profiles, type VideoQuality } from '../desktop-media'
import { useConnectionSettings, routes, frameRates, bitrates, buffers } from '../connection-settings'
import SelectControl from './SelectControl.vue'
import SolarIcon from './SolarIcon.vue'

const props = withDefaults(defineProps<{ live?: boolean; supported?: boolean; effective?: VideoQuality; bufferRejected?: boolean }>(), { supported: true })
const store = useConnectionSettings()
const prefs = store.prefs
const bufferSupported = !!globalThis.RTCRtpReceiver && 'jitterBufferTarget' in RTCRtpReceiver.prototype
const full = !!document.fullscreenEnabled && !!HTMLElement.prototype.requestFullscreen
const routeHelp = computed(() => {
  if (prefs.route === 'auto') return 'Прямой путь в приоритете. При необходимости используется TURN, если он настроен.'
  if (prefs.route === 'direct') return 'Без ретрансляции. STUN остаётся доступен. Соединение через разные сети может не установиться.'
  return 'Браузер использует только выбранный TURN. На сервере нужен подходящий ретранслятор.'
})
const selectedQuality = computed(() => prefs.profile === 'auto' ? props.effective ?? 'balanced' : prefs.profile)
const target = computed(() => Math.min(Number(prefs.bitrate) || 4500, { economy: 900, balanced: 2500, detail: 4500 }[selectedQuality.value]))
</script>

<template>
  <div class="connection-settings">
    <section v-if="!live">
      <label>Маршрут ICE
        <SelectControl v-model="prefs.route" name="route">
          <option v-for="(label, key) in routes" :key="key" :value="key">{{ label }}</option>
        </SelectControl>
      </label>
      <p class="small-note">{{ routeHelp }}</p>
    </section>
    <p v-else class="small-note">{{ routes[prefs.route] }} · маршрут выбирается до подключения.</p>
    <section v-if="supported">
      <label>Качество видео
        <SelectControl v-model="prefs.profile" name="quality">
          <option v-for="(label, key) in profiles" :key="key" :value="key">{{ label }}</option>
        </SelectControl>
      </label>
      <div class="video-limits">
        <label>Частота кадров
          <SelectControl v-model="prefs.fps" name="fps">
            <option v-for="rate in frameRates" :key="rate" :value="rate">{{ rate }} кадр/с</option>
          </SelectControl>
        </label>
        <label>Битрейт, кбит/с
          <SelectControl v-model="prefs.bitrate" name="bitrate">
            <option v-for="limit in bitrates" :key="limit" :value="limit">{{ limit === '0' ? 'По профилю' : 'До ' + limit }}</option>
          </SelectControl>
        </label>
      </div>
      <p class="small-note" role="status">{{ profiles[selectedQuality] }} · цель {{ target }} кбит/с. Фактический поток зависит от изображения и сети.</p>
      <label class="check-option"><span class="checkbox"><input v-model="prefs.software" name="software" type="checkbox"><SolarIcon name="check" /></span>Только программный H.264</label>
      <p class="small-note">Если видеодрайвер работает нестабильно, включите программное кодирование. Нагрузка на процессор ПК может вырасти.</p>
    </section>
    <p v-else class="small-note">Для управления качеством обновите агент Windows.</p>
    <section v-if="bufferSupported">
      <label>Целевой буфер видео
        <SelectControl v-model="prefs.buffer" name="buffer">
          <option v-for="ms in buffers" :key="ms" :value="ms">{{ ms === 'auto' ? 'Выбирает браузер' : ms + ' мс' }}</option>
        </SelectControl>
      </label>
      <p class="small-note">{{ bufferRejected ? 'Браузер отклонил настройку. Размер буфера выбран автоматически.' : 'Меньше — быстрее отклик. Больше — плавнее видео при нестабильной сети. Браузер может изменить значение.' }}</p>
    </section>
    <section v-if="!live">
      <label>Касания при подключении
        <SelectControl v-model="prefs.pointer" name="pointer">
          <option value="direct">Прямое управление</option><option value="trackpad">Тачпад</option>
        </SelectControl>
      </label>
      <label v-if="full" class="check-option"><span class="checkbox"><input v-model="prefs.fullscreen" type="checkbox" name="fullscreen"><SolarIcon name="check" /></span>Открывать на весь экран</label>
    </section>
    <p class="small-note">{{ store.temporary ? 'Хранилище недоступно. Изменения действуют в этой вкладке.' : 'Параметры сохраняются в этом браузере. Разрешения запрашиваются для каждого сеанса.' }}</p>
    <button type="button" class="reset-connection" @click="store.reset(live)"><SolarIcon name="refresh" />{{ live ? 'Сбросить параметры видео' : 'Сбросить настройки' }}</button>
  </div>
</template>
