<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { keys, keyLabel, mainRows, navigation, numpad, phoneFunctions, phoneMain, phoneModifiers, supportedKey, type KeyCode, type KeyboardVersion } from '../desktop-input'
import type { Input } from '../desktop'
import { keyTouches, screenKeys, textEvents, readPad, rememberPad } from '../keyboard'
import SelectControl from './SelectControl.vue'

const props = defineProps<{ version: KeyboardVersion }>()
const emit = defineEmits<{ input: [event: Input] }>()
const language = ref<'ru' | 'en'>('en')
const text = ref('')
const composing = ref(false)
const field = ref<HTMLInputElement>()
const viewport = matchMedia('(max-width: 760px)')
const narrow = ref(viewport.matches)
const section = ref('main')
const showPad = ref(readPad())
watch(showPad, value => {
  touches.release()
  if (section.value === 'pad' && !value) section.value = 'main'
  rememberPad(value)
})
const pressed = reactive(new Set<KeyCode>())
const controller = screenKeys(event => emit('input', event), pressed)
const touches = keyTouches(controller)
function layout() {
  touches.release()
  narrow.value = viewport.matches
  section.value = 'main'
}
function choose(block: string) {
  if (block === 'text') touches.release()
  section.value = block
}
const shifted = computed(() => pressed.has('ShiftLeft') || pressed.has('ShiftRight'))
const label = (code: KeyCode) => keyLabel(code, language.value, shifted.value)
function accessible(code: KeyCode) {
  const name = label(code)
  if (keys[code].modifier) return name + (code.endsWith('Left') ? ' слева' : ' справа')
  if (code.startsWith('Numpad')) return 'NumPad ' + (code === 'NumpadDecimal' ? 'Decimal' : name)
  if (code.startsWith('Arrow')) return ({ ArrowUp: 'Вверх', ArrowDown: 'Вниз', ArrowLeft: 'Влево', ArrowRight: 'Вправо' } as Record<string, string>)[code]
  return ({ PrintScreen: 'Print Screen', ScrollLock: 'Scroll Lock', CapsLock: 'Caps Lock', NumLock: 'Num Lock', ContextMenu: 'Context Menu' } as Record<string, string>)[code] ?? name
}
const groups = computed(() => [
  { name: 'Основные клавиши', block: 'main', short: language.value === 'ru' ? 'АБВ' : 'ABC', rows: narrow.value ? [phoneMain] : mainRows },
  ...(narrow.value ? [{ name: 'Цифры и функции', block: 'fn', short: '123/F', rows: [phoneFunctions] }] : []),
  { name: 'Навигация', block: 'nav', short: '↔', rows: [navigation] },
  ...(showPad.value && props.version === 2 ? [{ name: 'NumPad', block: 'pad', short: 'Num', rows: [numpad] }] : []),
  ...(narrow.value ? [{ name: 'Модификаторы', block: 'mod', short: '', rows: [phoneModifiers] }] : []),
])
const tabs = computed(() => [...groups.value.filter(({ short }) => short), { name: 'Текст и IME', short: 'Текст', block: 'text' }])
function caption(code: KeyCode) {
  if (narrow.value && keys[code].modifier) return label(code) + (code.endsWith('Left') ? ' L' : ' R')
  return label(code)
}
const packets = computed(() => textEvents(text.value))
function down(event: PointerEvent, code: KeyCode) {
  if (event.button !== 0) return
  event.preventDefault()
  const target = event.currentTarget as HTMLButtonElement
  target.setPointerCapture(event.pointerId)
  if (event.pointerType === 'touch') touches.down(code, event.pointerId, event.clientX, event.clientY)
  else controller.down(code, event.pointerId)
}
function activate(event: MouseEvent, code: KeyCode) {
  if (event.detail !== 0) return
  controller.down(code, -1)
  controller.up(-1)
}
function submit() {
  if (composing.value || !packets.value.length) return
  touches.release()
  for (const event of packets.value) emit('input', event)
  text.value = ''
  field.value?.focus()
}
function hide() { if (document.hidden) touches.release() }
onMounted(() => {
  viewport.addEventListener('change', layout)
  window.addEventListener('resize', touches.release)
  window.addEventListener('blur', touches.release)
  window.addEventListener('offline', touches.release)
  document.addEventListener('visibilitychange', hide)
  document.addEventListener('fullscreenchange', touches.release)
})
onBeforeUnmount(() => {
  viewport.removeEventListener('change', layout)
  window.removeEventListener('resize', touches.release)
  window.removeEventListener('blur', touches.release)
  window.removeEventListener('offline', touches.release)
  document.removeEventListener('visibilitychange', hide)
  document.removeEventListener('fullscreenchange', touches.release)
  touches.release()
})
</script>

<template>
  <div class="keyboard-panel">
    <div v-if="narrow" class="key-tabs" role="group" aria-label="Раздел клавиатуры">
      <button v-for="tab in tabs" :key="tab.block" type="button" :aria-label="tab.name" :data-section="tab.block"
        :aria-pressed="section === tab.block" @click="choose(tab.block)">{{ tab.short }}</button>
    </div>
    <div class="toolbar keyboard-settings">
      <label><span>Подписи</span>
        <SelectControl v-model="language" aria-label="Язык подписей клавиш" @focus="touches.release">
          <option value="en">EN</option><option value="ru">RU</option>
        </SelectControl>
      </label>
      <button v-if="version === 2" type="button" :aria-pressed="showPad" @click="showPad = !showPad">{{ showPad ? 'Скрыть' : 'Показать' }} NumPad</button>
    </div>
    <p v-if="version === 1" role="status" class="notice">Для NumPad, Win и дополнительных клавиш обновите агент Windows.</p>
    <div class="key-blocks" :class="{ 'has-pad': showPad && version === 2 }" :hidden="narrow && section === 'text'">
      <div v-for="group in groups" :key="group.block" :hidden="narrow && group.block !== 'mod' && group.block !== section" role="group" :aria-label="group.name" class="key-block" :class="'keys-' + group.block">
        <h3>{{ group.name }}</h3>
        <div v-for="(row, index) in group.rows" :key="index" class="key-row">
          <button v-for="code in row" :key="code" type="button" class="keycap" :data-code="code"
            :disabled="!supportedKey(code, version)" :title="accessible(code)" :aria-label="accessible(code)"
            :aria-pressed="pressed.has(code)" @contextmenu.prevent
            @pointerdown="down($event, code)" @pointerup="touches.up($event.pointerId)"
            @pointermove="touches.move($event.pointerId, $event.clientX, $event.clientY)"
            @pointercancel="touches.release" @lostpointercapture="touches.lost($event.pointerId)"
            @click="activate($event, code)">{{ caption(code) }}</button>
        </div>
      </div>
    </div>
    <form class="keyboard-text" :hidden="narrow && section !== 'text'" @submit.prevent="submit">
      <label>Текст с телефона, вставка или IME
        <input ref="field" v-model="text" maxlength="240" autocomplete="off" autocapitalize="off" spellcheck="false"
          @focus="touches.release" @compositionstart="composing = true" @compositionend="composing = false">
      </label>
      <button type="submit" :disabled="composing || !packets.length">Отправить</button>
    </form>
    <p v-if="(!narrow || section === 'text') && text && !packets.length" role="alert" class="error">Уберите управляющие символы.</p>
    <p class="small-note keyboard-help">Подписи не меняют раскладку Windows. Язык ПК неизвестен. Нажмите Ctrl, Alt, Shift или Win для одного сочетания или удерживайте клавишу.</p>
    <p class="small-note keyboard-help">Ctrl+Alt+Del, защищённый рабочий стол и окна администратора недоступны.</p>
  </div>
</template>
