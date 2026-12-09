import { afterEach, expect, it, vi } from 'vitest'
import { abortableDelay } from './abortable-delay'

afterEach(() => vi.useRealTimers())

it('rejects an already aborted signal without scheduling a timer', async () => {
  vi.useFakeTimers()
  const reason = new Error('Stopped')
  await expect(abortableDelay(5000, AbortSignal.abort(reason))).rejects.toBe(reason)
  expect(vi.getTimerCount()).toBe(0)
})

it('cancels a pending delay immediately and releases its timer', async () => {
  vi.useFakeTimers()
  const controller = new AbortController()
  const reason = new Error('Stopped')
  const rejected = expect(abortableDelay(5000, controller.signal)).rejects.toBe(reason)
  controller.abort(reason)
  await rejected
  expect(vi.getTimerCount()).toBe(0)
})

it('finishes after the specified delay and detaches from the signal', async () => {
  vi.useFakeTimers()
  const controller = new AbortController()
  const unsubscribe = vi.spyOn(controller.signal, 'removeEventListener')
  const completed = vi.fn()
  const pending = abortableDelay(250, controller.signal).then(completed)
  await vi.advanceTimersByTimeAsync(249)
  expect(completed).not.toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(1)
  await pending
  expect(completed).toHaveBeenCalledOnce()
  expect(unsubscribe).toHaveBeenCalledWith('abort', expect.any(Function))
})
