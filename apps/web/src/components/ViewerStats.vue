<script setup lang="ts">
import { computed } from 'vue'
import type { DesktopStats } from '../desktop-stats'
import type { Phase } from '../desktop'
const props = defineProps<{ phase: Phase; stats: DesktopStats | null }>()
const pathLabel = computed(() => props.stats?.path === 'direct' ? 'Прямое соединение' : props.stats?.path === 'relay' ? 'TURN' : undefined)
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
</script>

<template>
  <div class="viewer-stats">
    <p v-if="phase === 'recovering'">Статистика появится после восстановления связи.</p>
    <p v-else-if="!stats">Браузер пока не предоставил статистику.</p>
    <template v-else>
      <dl>
        <div><dt>Маршрут</dt><dd>{{ pathLabel ?? 'Не определён' }}</dd></div>
        <div v-if="stats.iceRestarts"><dt>Перезапуски ICE</dt><dd>{{ stats.iceRestarts }}</dd></div>
        <div v-if="stats.browserRelayProtocol"><dt>Браузер до TURN</dt><dd>{{ stats.browserRelayProtocol.toUpperCase() }}</dd></div>
        <div><dt>Сетевой RTT</dt><dd>{{ metric(stats.rttMs, 'мс') }}</dd></div>
        <div><dt>Буфер видео</dt><dd>{{ metric(stats.videoBufferMs, 'мс') }}</dd></div>
        <div><dt>Декодирование кадра</dt><dd>{{ metric(stats.videoDecodeMs, 'мс') }}</dd></div>
        <div><dt>Разрешение</dt><dd>{{ stats.resolution ? `${stats.resolution.width} × ${stats.resolution.height}` : '—' }}</dd></div>
        <div><dt>Видеокодек</dt><dd>{{ stats.codec === 'H264' ? 'H.264' : stats.codec ?? '—' }}</dd></div>
        <div v-if="stats.encoder"><dt>Кодирование на ПК</dt><dd>{{ stats.encoder === 'hardware' ? 'Аппаратное' : 'Программное' }}</dd></div>
        <div><dt>Декодировано</dt><dd>{{ metric(stats.fps, 'кадр/с') }}</dd></div>
        <div><dt>Входящий видеобитрейт</dt><dd>{{ bitrate(stats.bitrateBps) }}</dd></div>
        <div><dt>Потери RTP-видео</dt><dd>{{ metric(stats.packetLossPercent, '%') }}</dd></div>
      </dl>
      <p>RTT показывает время обмена по сети, а не задержку от нажатия до изображения. Прочерк означает, что замер недоступен.</p>
    </template>
  </div>
</template>
