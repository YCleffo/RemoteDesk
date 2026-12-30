// Only inside a disposable production test directory with its own PG cluster.
// No external target, live accounts, captured data, or real remote input.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash, randomBytes, randomUUID } from 'node:crypto'
import { readFileSync, realpathSync } from 'node:fs'
import { Agent, request } from 'node:http'
import { networkInterfaces } from 'node:os'
import { setTimeout as sleep } from 'node:timers/promises'

const env = process.env
const ci = env.GITHUB_ACTIONS === 'true' && env.RUNNER_ENVIRONMENT === 'github-hosted' && env.RUNNER_OS === 'Linux'
const isolated = process.cwd() === '/tmp/rd-capacity' && Object.values(networkInterfaces()).flat().every(n => n.internal)
assert.ok(ci || isolated)
assert.equal(env.PGHOST, '127.0.0.1')
assert.equal(env.PGPORT, '25432')
assert.equal(env.PGUSER, 'remotedesk_owner')
assert.equal(env.PGDATABASE, 'remotedesk')
assert.equal(env.PGSSLMODE, 'verify-full')
assert.equal(env.PGSSLROOTCERT, process.cwd() + '/fullchain.pem')
assert.equal(env.PGPASSFILE, process.cwd() + '/pgpass')
const cluster = readFileSync('db/postmaster.pid', 'utf8').split('\n')
assert.equal(cluster[1], realpathSync('db'))
assert.equal(cluster[3], env.PGPORT)
assert.equal(realpathSync('/proc/' + cluster[0] + '/cwd'), realpathSync('db'))

const count = 1000
const token = () => randomBytes(32).toString('base64url')
const hash = value => createHash('sha256').update(value).digest('hex')
const fixtures = Array.from({ length: count }, () => ({
  account: randomUUID(), deviceId: randomUUID(), id: randomUUID(), browser: token(), host: token(),
}))
function sql(input) {
  const result = spawnSync('psql', ['-X', '-w', '-qAt', '-v', 'ON_ERROR_STOP=1'], {
    input, timeout: 15000, encoding: 'utf8', stdio: ['pipe', 'pipe', 'ignore'],
  })
  assert.equal(result.status, 0, 'isolated fixture SQL failed')
  return result.stdout.trim()
}
assert.equal(sql('SELECT count(*) FROM connection_grants;'), '0')
// Fixtures start authenticated. Login throughput is a separate bcrypt workload.
sql([
  'BEGIN;',
  'COPY accounts (id,email,password_hash) FROM STDIN;',
  ...fixtures.map(f => [f.account, f.account + '@example.invalid', '!'].join('\t')),
  '\\.',
  'COPY devices (id,account_id,name,token_hash) FROM STDIN;',
  ...fixtures.map(f => [f.deviceId, f.account, 'Synthetic host', '\\\\x' + hash(f.host)].join('\t')),
  '\\.',
  'COPY auth_sessions (account_id,token_hash,expires_at) FROM STDIN;',
  ...fixtures.map(f => [f.account, '\\\\x' + hash(f.browser), new Date(Date.now()+300000).toISOString()].join('\t')),
  '\\.',
  'COMMIT;',
  'ANALYZE devices; ANALYZE auth_sessions; ANALYZE accounts;',
].join('\n') + '\n')

const pool = new Agent({ keepAlive: true, maxSockets: 48, maxFreeSockets: 48 })
const elapsed = [], stable = []
const offer = [
  'v=0','o=- 1 1 IN IP4 0.0.0.0','s=-','t=0 0',
  'm=video 9 UDP/TLS/RTP/SAVPF 102','c=IN IP4 0.0.0.0','a=mid:0','a=recvonly',
  'a=setup:actpass','a=ice-ufrag:synthetic','a=ice-pwd:synthetic-password',
  'a=fingerprint:sha-256 '+Array(32).fill('AA').join(':'),'a=rtpmap:102 H264/90000',
  'm=application 9 UDP/DTLS/SCTP webrtc-datachannel','c=IN IP4 0.0.0.0','a=sctp-port:5000','',
].join('\r\n')
const answer = offer.replace('recvonly','sendonly').replace('actpass','active')

function call(path, auth, payload, expected = 200, method = 'POST') {
  const headers = { 'Content-Type': 'application/json', 'X-RemoteDesk-Request': '1', ...auth }
  return new Promise((resolve, reject) => {
    const req = request({
      host: '127.0.0.1', port: 8080, agent: pool, method, headers, path,
      signal: AbortSignal.timeout(5000),
    }, res => {
      let text = ''
      res.setEncoding('utf8')
      res.on('data', chunk => { text += chunk })
      res.on('error', reject)
      res.on('end', () => {
        if (res.statusCode !== expected) return reject(Error(method + ' expected ' + expected + ', received ' + res.statusCode))
        try { resolve(path === '/metrics' ? text : text && JSON.parse(text)) }
        catch { reject(Error('invalid response')) }
      })
    })
    req.on('error', reject)
    req.end(payload && JSON.stringify(payload))
  })
}

let end
async function session(f, index) {
  await sleep(index * 10)
  const host = { Authorization: 'Bearer ' + f.host }
  const viewer = { Cookie: 'remotedesk_session=' + f.browser }
  const api = '/api/v1/'
  const path = 'desktop/' + f.id
  const agent = api + 'agent/' + path
  await call(api+'agent/desktop', host, { mediaVersion: 1 }, 204)
  await call(api+'desktop', viewer, { id: f.id, deviceId: f.deviceId, scope: 'control', offer }, 201)
  const found = await call(api+'agent/desktop', host, { mediaVersion: 1 })
  assert.ok(found.id === f.id && found.offer === offer)
  await call(agent, host, { answer })
  await call(agent, host, { connected: true })
  async function renew(isHost) {
    let adapted = false, expires = Infinity
    while (performance.now() < end) {
      const start = performance.now()
      const snap = isHost ? await call(agent, host, { connected: true, encoder:'hardware' })
        : await call(api+path, viewer, { quality:'detail', fps:30 })
      const ms = performance.now() - start
      assert.ok(snap.id === f.id, 'renewal session mismatch')
      assert.equal(snap.phase, 'active')
      assert.ok(snap.leaseMs > 0 && snap.leaseMs <= 6000, 'invalid renewal duration')
      assert.ok(ms < snap.leaseMs && start+ms < expires,
        'lease missed, elapsed_ms=' + Math.round(ms) + ' lease_ms=' + snap.leaseMs + ' previous_remaining_ms=' + Math.round(expires-start))
      expires = start + snap.leaseMs
      elapsed.push(ms)
      if (snap.pollAfterMs === 1100) { adapted = true; stable.push(ms) }
      await sleep(snap.pollAfterMs ?? (isHost ? 350 : 750))
    }
    assert.ok(adapted, 'missing stable poll hint')
  }
  await Promise.all([renew(true), renew(false)])
  await call(api+path, viewer, undefined, 204, 'DELETE')
  await call(agent, host, { connected:true }, 404)
}

async function sample(start) {
  let last = start, previous = 0
  for (const second of [15, 25, 38, 48]) {
    await sleep(start + second*1000 - performance.now())
    const raw = await call('/metrics', {}, undefined, 200, 'GET')
    const m = Object.fromEntries(raw.trim().split('\n').map(line => line.split(' ')))
    const now = performance.now()
    console.log('t_s=%d active=%s polls_s=%d go_MiB=%d db_busy=%s db_waits=%s overload=%s',
      second, m.remotedesk_desktops_active, Math.round((elapsed.length-previous)*1000/(now-last)),
      Math.round(Number(m.remotedesk_go_memory_bytes)/1048576), m.remotedesk_db_busy,
      m.remotedesk_db_empty_acquires_total, m.remotedesk_http_overload_total)
    assert.equal(Number(m.remotedesk_desktops_active), count)
    assert.equal(m.remotedesk_http_overload_total, '0')
    previous = elapsed.length
    last = now
  }
}

try {
  const start = performance.now()
  end = start + 50000
  await Promise.all([sample(start), ...fixtures.map(session)])
  assert.equal(sql("SELECT count(*) FROM connection_grants WHERE kind='desktop' AND approved_at IS NOT NULL AND revoked_at IS NOT NULL;"), String(count))
  assert.match(await call('/metrics', {}, undefined, 200, 'GET'), /^remotedesk_desktops_active 0$/m)
  elapsed.sort((a,b) => a-b)
  stable.sort((a,b) => a-b)
  const percentile = (p, samples = elapsed) => samples[Math.ceil(samples.length*p)-1].toFixed(2)
  console.log('DESKTOP_DB_PASS sessions=%d revoked=%d polls=%d stable=%d p50_ms=%s p95_ms=%s p99_ms=%s max_ms=%s stable_p95_ms=%s',
    count, count, elapsed.length, stable.length, percentile(.5), percentile(.95), percentile(.99), percentile(1), percentile(.95,stable))
} catch (error) {
  console.error('DESKTOP_DB_FAIL after %d renewals: %s', elapsed.length, error.message)
  process.exit(1)
} finally {
  pool.destroy()
}
