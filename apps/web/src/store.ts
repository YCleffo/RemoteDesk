import { defineStore } from 'pinia'
import { parseStatus, type ServerStatus } from './status'

export const useStatusStore = defineStore('status', {
  state: () => ({ status: null as ServerStatus | null, registrationEnabled: false, loading: false }),
  actions: {
    async refresh() {
      if (this.loading) return
      this.loading = true
      this.status = null
      try {
        const response = await fetch('/api/v1/status', {
          cache: 'no-store', signal: AbortSignal.timeout(5000),
        })
        if (!response.ok) throw new Error('HTTP ' + response.status)
        this.status = parseStatus(await response.json())
        this.registrationEnabled = response.headers.get('X-RemoteDesk-Registration') === 'enabled'
      } catch {
        this.registrationEnabled = false
        this.status = null
      } finally {
        this.loading = false
      }
    },
  },
})
