import { ref, shallowRef, useTemplateRef, watch, type ComputedRef } from 'vue'

// Keep the audio element separate from the muted, inline video. A rejected
// autoplay request pauses remote capture until an explicit playback gesture.
export function usePlayback(active: ComputedRef<boolean>, notify: (muted: boolean) => void) {
  const element = useTemplateRef<HTMLAudioElement>('playbackElement')
  const stream = shallowRef<MediaStream>()
  const unavailable = ref(false)
  const muted = ref(false)
  const blocked = ref(false)
  let generation = 0

  function pause() {
    generation++
    if (element.value) {
      element.value.muted = true
      element.value.pause()
    }
  }
  function play() {
    const target = element.value
    if (!target || !stream.value || !active.value || unavailable.value) return
    const token = ++generation
    muted.value = blocked.value = false
    target.muted = false
    notify(false)
    void target.play().catch(() => {
      if (generation !== token) return
      pause()
      muted.value = blocked.value = true
      notify(true)
    })
  }
  function toggle() {
    if (muted.value) play()
    else {
      pause()
      muted.value = true
      notify(true)
    }
  }
  watch([element, stream, active, unavailable], ([target, media, enabled, failed]) => {
    if (!target || !media) return
    if (target.srcObject !== media) target.srcObject = media
    if (enabled && !failed && !muted.value) play()
    else pause()
  }, { flush: 'post' })
  function reset() {
    pause()
    if (element.value) element.value.srcObject = null
    stream.value?.getTracks().forEach(track => track.stop())
    stream.value = undefined
    unavailable.value = muted.value = blocked.value = false
  }
  return { stream, unavailable, muted, blocked, toggle, reset }
}
