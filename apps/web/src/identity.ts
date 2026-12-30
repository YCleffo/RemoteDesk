import { defineStore } from 'pinia'
import type { DataRights } from './desktop-data'

type Account = { id: string; email: string }
export type Device = { id: string; name: string; createdAt: string; revoked: boolean; online?: boolean; local?: boolean; dataVersion?: number; mediaVersion?: number; monitorCount?: number }
type Enrollment = { id: string; code: string; expiresAt: string }
export type Grant = { id: string; deviceId: string; scope: 'view' | 'control'; data?: DataRights; audio?: boolean; monitors?: number; createdAt?: string; expiresAt: string; active: boolean; kind?: 'desktop' | 'diagnostic' }
export class ApiError extends Error {
  constructor(public status: number, public code: string) { super(code) }
}
export async function request<T>(path: string, method = 'GET', body?: unknown, signal = AbortSignal.timeout(10000)): Promise<T> {
  const response = await fetch('/api/v1' + path, {
    method, credentials: 'same-origin', cache: 'no-store',
    headers: { 'X-RemoteDesk-Request': '1', ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  })
  if (!response.ok) {
    const data = await response.json().catch(() => ({}))
    throw new ApiError(response.status, typeof data.error === 'string' ? data.error : 'request_failed')
  }
  return response.status === 204 ? undefined as T : await response.json() as T
}
function errorMessage(error: unknown): string {
  const messages: Record<string, string> = {
    invalid_credentials: 'Проверьте почту и пароль (при регистрации — от 12 символов, максимум 72 байта).',
    account_unavailable: 'Не удалось создать аккаунт с этой почтой.',
    unauthenticated: 'Сессия истекла. Войдите снова.',
    session_limit: 'Достигнут лимит активных сессий. Выйдите на другом устройстве или дождитесь истечения сессии.',
    rate_limited: 'Слишком много запросов. Повторите позже.',
    not_found: 'Объект не найден или уже отозван.',
    grant_active: 'Сеанс ещё действует. Сначала завершите его.',
    browser_proof_invalid: 'Не удалось определить этот ПК. Откройте сайт заново из меню RemoteDesk рядом с часами.',
  }
  return error instanceof ApiError ? messages[error.code] ?? 'Запрос не выполнен.' : 'Сервер недоступен.'
}
export const useIdentityStore = defineStore('identity', {
  state: () => ({
    account: null as Account | null, devices: [] as Device[], grants: [] as Grant[],
    enrollment: null as Enrollment | null, busy: false, initialized: false, error: '', localError: '',
  }),
  actions: {
    clear() {
      this.account = null; this.devices = []; this.grants = []; this.enrollment = null; this.localError = ''
    },
    async run(fn: () => Promise<void>) {
      if (this.busy) return
      this.busy = true; this.error = ''
      try { await fn() } catch (e) {
        if (e instanceof ApiError && e.status === 401) this.clear()
        this.error = errorMessage(e)
      } finally { this.busy = false }
    },
    async load() {
      const [devices, grants] = await Promise.all([request<Device[]>('/devices'), request<Grant[]>('/grants')])
      this.devices = devices; this.grants = grants
    },
    async init() {
      await this.run(async () => {
        try { this.account = await request<Account>('/auth/me') }
        catch (e) { if (e instanceof ApiError && e.status === 401) { this.clear(); return }; throw e }
        await this.load()
      })
      this.initialized = true
    },
    async authenticate(register: boolean, email: string, password: string) {
      await this.run(async () => {
        this.account = await request<Account>(register ? '/auth/register' : '/auth/login', 'POST', { email, password })
        await this.load()
      })
    },
    async logout() {
      await this.run(async () => {
        await request('/auth/logout', 'POST')
        this.clear()
      })
    },
    async generateEnrollment() {
      await this.run(async () => {
        this.enrollment = await request<Enrollment>('/enrollments', 'POST')
      })
    },
    async cancelEnrollment() {
      await this.run(async () => {
        if (!this.enrollment) return
        try { await request('/enrollments/' + this.enrollment.id, 'DELETE') }
        catch (e) { if (!(e instanceof ApiError && e.status === 404)) throw e }
        this.enrollment = null
      })
    },
    async revokeDevice(id: string) {
      await this.run(async () => { await request('/devices/' + id, 'DELETE'); await this.load() })
    },
    async revokeGrant(id: string) {
      await this.run(async () => { await request('/grants/' + id, 'DELETE'); await this.load() })
    },
    async deleteRevokedDevice(id: string) {
      await this.run(async () => { await request('/devices/' + id + '/record', 'DELETE'); await this.load() })
    },
    async hideGrant(id: string) {
      await this.run(async () => { await request('/grants/' + id + '/history', 'DELETE'); await this.load() })
    },
    async markBrowser(proof: string) {
      this.localError = ''
      await this.run(async () => {
        try { await request('/browser/device', 'POST', { proof }); await this.load() }
        catch (e) { this.localError = errorMessage(e) }
      })
    },
  },
})
