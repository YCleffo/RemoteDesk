// Bounded read-only local API check. No real accounts, writes, or arbitrary targets.
import assert from 'node:assert/strict'
import { performance } from 'node:perf_hooks'

import { localHTTPS } from './local-origin.mjs'

const lan = process.argv.includes('--lan')
const base = lan ? localHTTPS() : 'http://127.0.0.1:8080'
const workers = 8
const rounds = 10
const paths = lan ? ['/api/v1/status', '/api/v1/auth/me'] : ['/healthz', '/readyz', '/api/v1/status', '/api/v1/auth/me']
const timings = []
const overall = AbortSignal.timeout(20000)
async function check(path) {
  const started = performance.now()
  const response = await fetch(base + path, {
    method: 'GET', cache: 'no-store', redirect: 'error',
    signal: AbortSignal.any([overall, AbortSignal.timeout(3000)]),
  })
  const expected = path.endsWith('/auth/me') ? 401 : 200
  assert.equal(response.status, expected, path)
  assert.equal(response.headers.get('cache-control'), 'no-store')
  assert.equal(response.headers.get('x-content-type-options'), 'nosniff')
  const body = await response.json()
  if (path === '/api/v1/status') {
    assert.ok(body.stage === 'identity' || body.stage === 'desktop')
    assert.equal(body.remoteAccess, body.stage === 'desktop')
  }
  timings.push(performance.now()-started)
}
const start=performance.now()
const results=await Promise.allSettled(Array.from({length:workers},async(_,index)=>{
  for(let i=0;i<rounds;i++) {
    overall.throwIfAborted()
    await check(paths[(i+index)%paths.length])
  }
}))
for (const result of results) if(result.status==='rejected') throw result.reason
assert.equal(timings.length,workers*rounds)
timings.sort((a,b)=>a-b)
const elapsed=performance.now()-start
const p=q=>timings[Math.ceil(timings.length*q)-1].toFixed(2)
console.log('LOCAL_READONLY_LOAD_PASS requests='+timings.length+' concurrency='+workers+' elapsed_ms='+elapsed.toFixed(2)+' p50_ms='+p(.5)+' p95_ms='+p(.95)+' max_ms='+p(1))
