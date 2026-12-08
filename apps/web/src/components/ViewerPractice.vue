<script setup lang="ts">
import { onUnmounted, ref } from 'vue'
import { center, localPoint, modeLabels, movePractice, type Point, type PracticeMode } from '../viewer-practice'

const mode = ref<PracticeMode>('mouse')
const position = ref<Point>({ ...center })
const surface = ref<HTMLDivElement | null>(null)
let active: number | undefined
let previous: Point = center

const descriptions: Record<PracticeMode, string> = {
  mouse: 'Указатель следует за движением мыши.',
  trackpad: 'Нажмите и перемещайте палец или мышь. Указатель движется относительно предыдущего положения.',
  touch: 'Коснитесь области, чтобы переместить метку. Перетаскивание тоже работает.',
  'view-only': 'Движения указателя отключены.',
}
function finish() {
  const id = active
  active = undefined
  if (id !== undefined && surface.value?.hasPointerCapture(id)) surface.value.releasePointerCapture(id)
}
function select(next: PracticeMode) {
  finish()
  mode.value = next
  position.value = { ...center }
}
function point(event: PointerEvent): Point {
  const rect = surface.value!.getBoundingClientRect()
  return localPoint((event.clientX - rect.left) / rect.width, (event.clientY - rect.top) / rect.height)
}
function down(event: PointerEvent) {
  if (!event.isPrimary || event.button !== 0 || mode.value === 'view-only' || active !== undefined) return
  active = event.pointerId
  previous = point(event)
  position.value = movePractice(mode.value, position.value, previous, previous, true)
  try { surface.value?.setPointerCapture(active) } catch { finish() }
}
function move(event: PointerEvent) {
  if (!event.isPrimary || (active !== undefined && event.pointerId !== active) || !surface.value) return
  const next = point(event)
  position.value = movePractice(mode.value, position.value, previous, next, active === event.pointerId)
  previous = next
}
function end(event: PointerEvent) { if (active === event.pointerId) finish() }
onUnmounted(finish)
</script>

<template>
  <div class="practice">
    <div class="toolbar"><h3>Локальный тренажёр ввода</h3><span class="tag">Без подключения</span></div>
    <p>Упражнение только в этом окне, без передачи ввода на устройство.</p>
    <div class="practice-modes" role="group" aria-label="Режим тренажёра">
      <button v-for="(label, key) in modeLabels" :key="key" type="button" :aria-pressed="mode === key" @click="select(key)">{{ label }}</button>
    </div>
    <p>{{ descriptions[mode] }}</p>
    <div ref="surface" class="practice-surface" :class="{ 'practice-active': mode !== 'view-only' }" aria-label="Локальная область упражнения" @pointerdown="down" @pointermove="move" @pointerup="end" @pointercancel="end" @lostpointercapture="end">
      <span class="practice-cross" aria-hidden="true"></span>
      <span class="practice-cursor" aria-hidden="true" :style="{ left: (position.x * 100) + '%', top: (position.y * 100) + '%' }"></span>
      <span class="practice-label">Локальная область</span>
    </div>
    <button type="button" @click="finish(); position = { ...center }">Сбросить положение</button>
  </div>
</template>
