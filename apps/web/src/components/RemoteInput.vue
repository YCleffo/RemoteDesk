<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import type { Input } from '../desktop'
import { initialZoom, keys, supportedKey, videoPoint, wheelSteps, zoomBetween, type Zoom, type KeyCode, type KeyboardVersion } from '../desktop-input'

const props = defineProps<{
  video: HTMLVideoElement; enabled: boolean; blocked: boolean; mode: 'direct' | 'trackpad'; version: KeyboardVersion
}>()
const emit = defineEmits<{ input: [event: Input]; zoom: [value: boolean]; drag: [value: boolean] }>()
type Point = { x: number; y: number }
const surface = ref<HTMLElement>()
const zoom = ref<Zoom>({ ...initialZoom })
const touches = new Map<number, Point>()
const heldKeys = new Set<KeyCode>()
const wheelMotion = wheelSteps()
const cursor = reactive({ x: 32768, y: 32768 })
const viewport = reactive({ w: 0, h: 0, videoW: 0, videoH: 0 })
let pinch: { start: Zoom; x: number; y: number; distance: number; action?: 'zoom' | 'scroll' } | undefined
let pointer: { id: number; button: number; x: number; y: number; distance: number; held: boolean; pad: boolean } | undefined
let dragNext = false
let longPress: number | undefined
let move: Point | undefined
let raf = 0
let gestureFrame = 0
let observer: ResizeObserver | undefined
const fit = computed(() => Math.min(viewport.w / viewport.videoW, viewport.h / viewport.videoH))
const marker = computed(() => {
  if (!Number.isFinite(fit.value) || fit.value <= 0) return undefined
  const width = viewport.videoW * fit.value * zoom.value.scale, height = viewport.videoH * fit.value * zoom.value.scale
  return { left: (viewport.w - width) / 2 + width * cursor.x / 65535 + zoom.value.x + 'px',
    top: (viewport.h - height) / 2 + height * cursor.y / 65535 + zoom.value.y + 'px' }
})
function send(event: Input) {
  if (props.enabled || event.t === 'release') emit('input', event)
}
function flush() {
  if (raf) cancelAnimationFrame(raf)
  raf = 0
  if (move && !props.blocked) send({ t: 'move', ...move })
  move = undefined
}
function point(event: MouseEvent, clamp = false) {
  return videoPoint(props.video.getBoundingClientRect(), props.video.videoWidth, props.video.videoHeight, event.clientX, event.clientY, clamp)
}
function position(p: Point, immediate = false) {
  Object.assign(cursor, p)
  if (immediate) {
    move = undefined; flush()
    send({ t: 'move', ...p })
  } else {
    move = { ...p }
    if (!raf) raf = requestAnimationFrame(flush)
  }
}
function release() {
  wheelMotion.reset()
  clearTimeout(longPress)
  move = undefined; flush(); pointer = undefined; touches.clear(); pinch = undefined
  if (gestureFrame) cancelAnimationFrame(gestureFrame)
  gestureFrame = 0
  dragNext = false; emit('drag', false)
  heldKeys.clear()
  send({ t: 'release' })
}
function resetZoom() {
  zoom.value = { ...initialZoom }; props.video.style.transform = ''; emit('zoom', false)
}
function resize() {
  const rect = surface.value?.getBoundingClientRect()
  if (!rect) return
  if (rect.width !== viewport.w || rect.height !== viewport.h || props.video.videoWidth !== viewport.videoW || props.video.videoHeight !== viewport.videoH) {
    if (viewport.w) release()
    resetZoom()
    Object.assign(viewport, { w: rect.width, h: rect.height, videoW: props.video.videoWidth, videoH: props.video.videoHeight })
  }
}
function touchPair() {
  const [a, b] = touches.values()
  const rect = surface.value?.getBoundingClientRect()
  if (!a || !b || !rect) return
  return {
    x: (a.x + b.x) / 2 - rect.left - rect.width / 2,
    y: (a.y + b.y) / 2 - rect.top - rect.height / 2,
    distance: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)),
  }
}
function down(event: PointerEvent) {
  if (props.blocked) return
  const target = event.currentTarget as HTMLElement
  const touch = event.pointerType === 'touch'
  if (touch) {
    if (touches.size >= 2) return
    target.setPointerCapture(event.pointerId)
    touches.set(event.pointerId, { x: event.clientX, y: event.clientY })
    const pair = touchPair()
    if (pair) {
      clearTimeout(longPress)
      if (pointer?.held) send({ t: 'button', button: pointer.button, down: false })
      pointer = undefined; move = undefined; flush()
      pinch = { ...pair, start: zoom.value }
      return
    }
  }
  if (!props.enabled || pointer || event.button < 0 || event.button > 2) return
  const pad = props.mode === 'trackpad' && touch
  const p = pad ? cursor : point(event)
  if (!p) return
  event.preventDefault()
  target.focus({ preventScroll: true }); target.setPointerCapture(event.pointerId)
  const held = !touch || (pad && dragNext)
  pointer = { id: event.pointerId, button: event.button, x: event.clientX, y: event.clientY, distance: 0, held, pad }
  dragNext = false; emit('drag', false)
  if (held) { position(p, true); send({ t: 'button', button: event.button, down: true }) }
  else {
    longPress = window.setTimeout(() => {
      if (!pointer || pointer.held || pointer.distance >= 7 || !props.enabled || props.blocked) return
      pointer = undefined
      Object.assign(cursor, p); click(2)
    }, 550)
  }
}
function gesture() {
  if (gestureFrame) cancelAnimationFrame(gestureFrame)
  gestureFrame = 0
  const pair = touchPair()
  if (!pinch || !pair || !Number.isFinite(fit.value) || fit.value <= 0) return
  if (!pinch.action && props.mode === 'trackpad' && props.enabled && pinch.start.scale === 1) {
    if (Math.abs(pair.distance - pinch.distance) > 9) pinch.action = 'zoom'
    else if (Math.max(Math.abs(pair.x - pinch.x), Math.abs(pair.y - pinch.y)) >= 16) pinch.action = 'scroll'
    else return
  }
  if (pinch.action === 'scroll') {
    const ticks = (delta: number) => Math.max(-4, Math.min(4, Math.trunc(delta / 16)))
    const x = ticks(pinch.x - pair.x), y = ticks(pair.y - pinch.y)
    if ((x || y) && props.enabled) {
      position(cursor, true)
      send({ t: 'wheel', x, y })
      pinch.x -= x * 16
      pinch.y += y * 16
    }
    return
  }
  const next = zoomBetween(pinch.start, pair.distance / pinch.distance, pinch, pair,
    { x: viewport.w, y: viewport.h }, { x: viewport.videoW * fit.value, y: viewport.videoH * fit.value })
  zoom.value = next; emit('zoom', next.scale !== 1)
  props.video.style.transform = 'translate(' + next.x + 'px,' + next.y + 'px) scale(' + next.scale + ')'
}
function moved(event: PointerEvent) {
  if (props.blocked) return
  if (event.pointerType === 'touch' && touches.has(event.pointerId)) {
    touches.set(event.pointerId, { x: event.clientX, y: event.clientY })
    if (pinch) {
      // Browsers dispatch a separate pointermove per contact. Classify the
      // pair together, otherwise a parallel scroll can start as a pinch.
      if (!gestureFrame) gestureFrame = requestAnimationFrame(gesture)
      return
    }
  }
  if (!props.enabled || (pointer && pointer.id !== event.pointerId)) return
  if (!pointer?.pad) {
    const p = point(event, !!pointer)
    if (!p) return
    if (pointer && !pointer.held) {
      if (Math.hypot(event.clientX - pointer.x, event.clientY - pointer.y) < 10) return
      clearTimeout(longPress)
      const start = videoPoint(props.video.getBoundingClientRect(), props.video.videoWidth, props.video.videoHeight, pointer.x, pointer.y, true)
      if (!start) return
      position(start, true); send({ t: 'button', button: pointer.button, down: true }); pointer.held = true
    }
    if (pointer || event.pointerType === 'mouse') position(p)
  } else {
    const dx = event.clientX - pointer.x, dy = event.clientY - pointer.y
    pointer.distance += Math.hypot(dx, dy); pointer.x = event.clientX; pointer.y = event.clientY
    const scale = fit.value * zoom.value.scale
    if (!Number.isFinite(scale) || scale <= 0) return
    const axis = (start: number, delta: number, pixels: number) =>
      Math.max(0, Math.min(65535, start + Math.round(delta * 65535 / (scale * pixels))))
    position({ x: axis(cursor.x, dx, viewport.videoW), y: axis(cursor.y, dy, viewport.videoH) })
  }
}
function up(event: PointerEvent) {
  if (event.pointerType === 'touch') {
    if (gestureFrame) gesture()
    touches.delete(event.pointerId)
    if (pinch) {
      if (!touches.size) pinch = undefined
      return
    }
  }
  if (!pointer || pointer.id !== event.pointerId) return
  clearTimeout(longPress)
  const p = pointer; pointer = undefined
  if (!props.enabled || props.blocked) return
  if (!p.pad) {
    const at = point(event, true)
    if (at) position(at, true)
    if (!p.held) send({ t: 'button', button: p.button, down: true })
    send({ t: 'button', button: p.button, down: false })
  } else if (p.held) { flush(); send({ t: 'button', button: p.button, down: false }) }
  else if (p.distance < 7) click(p.button)
  else flush()
}
function click(button: number) {
  position(cursor, true)
  send({ t: 'button', button, down: true }); send({ t: 'button', button, down: false })
}
function armDrag() { dragNext = true; emit('drag', true) }
function wheel(event: WheelEvent) {
  if (!props.enabled || props.blocked) return
  const p = point(event)
  if (!p) { wheelMotion.reset(); return }
  const mode = event.deltaMode
  const delta = wheelMotion.sample(event.deltaX, event.deltaY, mode, performance.now())
  if (!delta) return
  position(p, true)
  send({ t: 'wheel', ...delta })
}
function scroll(direction: number) { position(cursor, true); send({ t: 'wheel', x: 0, y: direction }) }
function key(event: KeyboardEvent, down: boolean) {
  const code = event.code
  if (!props.enabled || props.blocked || !supportedKey(code, props.version) || code === 'Tab') return
  if (event.isComposing || event.keyCode === 229) { if (heldKeys.size) release(); return }
  event.preventDefault()
  if (down) {
    if (event.repeat && (!heldKeys.has(code) || !keys[code].repeat)) return
    heldKeys.add(code)
  } else if (!heldKeys.delete(code)) return
  send({ t: 'key', code, down })
}
defineExpose({ click, armDrag, scroll, resetZoom, release })
function onVisibility() { if (document.hidden) release() }
watch(() => props.enabled, value => { if (!value) release() }, { flush: 'sync' })
watch(() => props.blocked, value => { if (value) release() }, { flush: 'sync' })
watch(() => props.mode, release)
onMounted(() => {
  observer = new ResizeObserver(resize)
  if (surface.value) observer.observe(surface.value)
  props.video.addEventListener('resize', resize)
  resize()
  document.addEventListener('fullscreenchange', release)
  window.addEventListener('blur', release); window.addEventListener('offline', release)
  document.addEventListener('visibilitychange', onVisibility)
})
onBeforeUnmount(() => {
  observer?.disconnect(); props.video.removeEventListener('resize', resize)
  resetZoom(); release()
  document.removeEventListener('fullscreenchange', release)
  window.removeEventListener('blur', release); window.removeEventListener('offline', release)
  document.removeEventListener('visibilitychange', onVisibility)
})
</script>

<template>
  <div ref="surface" class="remote-pointer" :tabindex="enabled && !blocked ? 0 : -1" role="group" aria-label="Область удалённого рабочего стола"
    @pointerdown="down" @pointermove="moved" @pointerup="up" @pointercancel="release" @lostpointercapture="(pointer?.id === $event.pointerId || touches.has($event.pointerId)) && release()"
    @wheel.prevent="wheel" @contextmenu.prevent @keydown="key($event, true)" @keyup="key($event, false)" @blur="release">
    <span v-if="enabled && mode === 'trackpad' && marker" class="remote-cursor" :style="marker" aria-hidden="true" />
  </div>
</template>
