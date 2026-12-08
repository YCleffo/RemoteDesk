import { isNativeShell } from './client-mode'
// The browser owns installation; do not claim installed status without evidence.
export interface InstallPrompt extends Event {
  prompt(): Promise<void>
  userChoice: Promise<{ outcome: 'accepted' | 'dismissed' }>
}
export function supportsOfflinePage(production: boolean, secure: boolean, serviceWorkers: boolean): boolean {
  return production && secure && serviceWorkers
}
export function registerOfflinePage(): void {
  if (isNativeShell(window.location.search)) return
  if (!supportsOfflinePage(import.meta.env.PROD, window.isSecureContext, 'serviceWorker' in navigator)) return
  // Registration failure leaves the normal online website fully usable.
  void navigator.serviceWorker.register('/sw.js', { scope: '/', updateViaCache: 'none' }).catch(() => {})
}
