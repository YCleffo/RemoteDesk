<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import type { Input } from '../desktop'
import { supportedKey, videoPoint } from '../desktop-input'

const props = defineProps<{ video: HTMLVideoElement; enabled: boolean }>()
const emit = defineEmits<{ input: [event: Input] }>()
const mode = ref<'direct' | 'trackpad'>('direct')
const drag = ref(false)
const text = ref('')
const keyboard = ref<HTMLInputElement>()
const cursor = reactive({ x: 32768, y: 32768 })
const viewport = reactive({ w: 0, h: 0, videoW: 0, videoH: 0 })
function resize() {
  const rect = props.video.getBoundingClientRect()
  Object.assign(viewport, { w: rect.width, h: rect.height, videoW: props.video.videoWidth, videoH: props.video.videoHeight })
}
const marker = computed(() => {
  const scale = Math.min(viewport.w / viewport.videoW, viewport.h / viewport.videoH)
  if (!Number.isFinite(scale) || scale <= 0) return undefined
  const width = viewport.videoW * scale, height = viewport.videoH * scale
  return { left: `${(viewport.w - width) / 2 + width * cursor.x / 65535}px`, top: `${(viewport.h - height) / 2 + height * cursor.y / 65535}px` }
})
let videoSize: ResizeObserver | undefined
let pointer: { id: number; button: number; x: number; y: number; distance: number } | undefined
let move: typeof cursor | undefined
let raf = 0

function send(event: Input) { emit('input', event) }
function flush() {
  if (raf) cancelAnimationFrame(raf)
  raf = 0
  if (move && props.enabled) send({ t: 'move', ...move })
  move = undefined
}
function point(event: Pick<MouseEvent, 'clientX' | 'clientY'>, clamp = false) {
  return videoPoint(props.video.getBoundingClientRect(), props.video.videoWidth, props.video.videoHeight, event.clientX, event.clientY, clamp)
}
function position(p: typeof cursor, immediate = false) {
  Object.assign(cursor, p)
  move = { ...p }
  if (immediate) flush()
  else if (!raf) raf = requestAnimationFrame(flush)
}
function release() {
  if (raf) cancelAnimationFrame(raf)
  raf = 0; move = undefined; pointer = undefined; drag.value = false
  send({ t: 'release' })
}
function down(event: PointerEvent) {
  if (!props.enabled || pointer || event.button < 0 || event.button > 2) return
  const p = point(event)
  if (!p && mode.value === 'direct') return
  const target = event.currentTarget as HTMLElement
  event.preventDefault()
  target.focus({ preventScroll: true }); target.setPointerCapture(event.pointerId)
  pointer = { id: event.pointerId, button: event.button, x: event.clientX, y: event.clientY, distance: 0 }
  if (mode.value === 'direct' && p) { position(p, true); send({ t: 'button', button: event.button, down: true }) }
}
function moved(event: PointerEvent) {
  if (!props.enabled || (pointer && pointer.id !== event.pointerId)) return
  if (mode.value === 'direct') {
    const p = point(event, !!pointer)
    if (p && (pointer || event.pointerType === 'mouse')) position(p)
  } else if (pointer) {
    const dx = event.clientX - pointer.x, dy = event.clientY - pointer.y
    pointer.distance += Math.hypot(dx, dy); pointer.x = event.clientX; pointer.y = event.clientY
    const rect = props.video.getBoundingClientRect()
    const scale = Math.min(rect.width / props.video.videoWidth, rect.height / props.video.videoHeight) || 1
    const scaleAxis = (delta: number, dimension: number) => Math.round(delta * 65535 / (scale * (dimension || 1)))
    const clamp = (n: number) => Math.max(0, Math.min(65535, n))
    position({ x: clamp(cursor.x + scaleAxis(dx, props.video.videoWidth)), y: clamp(cursor.y + scaleAxis(dy, props.video.videoHeight)) })
  }
}
function up(event: PointerEvent) {
  if (!pointer || pointer.id !== event.pointerId) return
  const p = pointer; pointer = undefined
  if (!props.enabled) return
  if (mode.value === 'direct') {
    const at = point(event, true); if (at) position(at, true)
    send({ t: 'button', button: p.button, down: false })
  } else if (p.distance < 7 && !drag.value) click(p.button)
  else flush()
}
function click(button: number) {
  position(cursor, true)
  send({ t: 'button', button, down: true }); send({ t: 'button', button, down: false })
}
function toggleDrag() {
  position(cursor, true); drag.value = !drag.value; send({ t: 'button', button: 0, down: drag.value })
}
function wheel(event: WheelEvent) {
  if (!props.enabled) return
  const p = mode.value === 'direct' ? point(event) : cursor
  if (!p) return
  position(p, true)
  send({ t: 'wheel', x: Math.sign(event.deltaX), y: -Math.sign(event.deltaY) })
}
function scroll(direction: number) { position(cursor, true); send({ t: 'wheel', x: 0, y: direction }) }
function key(event: KeyboardEvent, pressed: boolean) {
  if (!props.enabled || !supportedKey(event.code) || event.code === 'Tab') return
  event.preventDefault()
  if (!event.repeat && !event.isComposing) send({ t: 'key', code: event.code, down: pressed })
}
function tapKey(code: string) { send({ t: 'key', code, down: true }); send({ t: 'key', code, down: false }) }
function showKeyboard() { keyboard.value?.focus() }
function sendText() {
  const value = Array.from(text.value).filter(c => !/[\u0000-\u001f\u007f-\u009f]/u.test(c))
  for (let i = 0; i < value.length; i += 24) send({ t: 'text', text: value.slice(i, i + 24).join('') })
  text.value = ''; keyboard.value?.focus()
}
function onVisibility() { if (document.hidden) release() }
watch(() => props.enabled, value => { if (!value) release() })
onMounted(() => {
  videoSize = new ResizeObserver(resize); videoSize.observe(props.video)
  props.video.addEventListener('resize', resize)
  resize()
  window.addEventListener('blur', release); window.addEventListener('offline', release)
  document.addEventListener('visibilitychange', onVisibility)
})
onBeforeUnmount(() => {
  videoSize?.disconnect(); props.video.removeEventListener('resize', resize)
  release(); window.removeEventListener('blur', release); window.removeEventListener('offline', release)
  document.removeEventListener('visibilitychange', onVisibility)
})
</script>

<template>
  <div class="remote-pointer" :class="{ interactive: enabled }" :tabindex="enabled ? 0 : -1" role="group" aria-label="Область удалённого ввода"
    @pointerdown="down" @pointermove="moved" @pointerup="up" @pointercancel="release" @lostpointercapture="pointer && release()"
    @wheel.prevent="wheel" @contextmenu.prevent @keydown="key($event, true)" @keyup="key($event, false)" @blur="release">
    <span v-if="mode === 'trackpad' && marker" class="remote-cursor" :style="marker" aria-hidden="true" />
  </div>
  <div class="remote-tools">
    <div class="toolbar">
      <label>Ввод <select v-model="mode" :disabled="!enabled" @change="release"><option value="direct">Прямой</option><option value="trackpad">Тачпад</option></select></label>
      <button type="button" :disabled="!enabled" @pointerdown.prevent @click="click(0)">Клик</button>
      <button type="button" :disabled="!enabled" @pointerdown.prevent @click="click(2)">Правый клик</button>
      <button v-if="mode === 'trackpad'" type="button" :disabled="!enabled" :aria-pressed="drag" @pointerdown.prevent @click="toggleDrag">{{ drag ? 'Отпустить' : 'Удерживать' }}</button>
      <button type="button" :disabled="!enabled" aria-label="Прокрутить вверх" @click="scroll(1)">↑</button>
      <button type="button" :disabled="!enabled" aria-label="Прокрутить вниз" @click="scroll(-1)">↓</button>
      <button type="button" :disabled="!enabled" @click="tapKey('Escape')">Esc</button>
      <button type="button" :disabled="!enabled" @click="tapKey('Enter')">Enter</button>
      <button type="button" :disabled="!enabled" @click="tapKey('Tab')">Tab</button>
      <button type="button" :disabled="!enabled" @click="showKeyboard">Клавиатура</button>
    </div>
    <form class="remote-text-form" @submit.prevent="sendText">
      <label>Текст для Windows <input ref="keyboard" v-model="text" :disabled="!enabled" maxlength="240" autocomplete="off" autocapitalize="off" spellcheck="false"></label>
      <button type="submit" :disabled="!enabled || !text">Отправить</button>
    </form>
  </div>
</template>
