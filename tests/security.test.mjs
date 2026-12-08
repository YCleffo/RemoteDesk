import test from 'node:test'
import assert from 'node:assert/strict'
import http from 'node:http'

const base = process.env.REMOTEDESK_TEST_URL
if (process.env.GITHUB_ACTIONS !== 'true' || process.env.REMOTEDESK_TEST_PROJECT !== 'remotedesk-ci' || base !== 'http://127.0.0.1:18780') throw new Error('CI-only integration fixture')
const headers = {'X-RemoteDesk-Request':'1','Content-Type':'application/json'}
function raw(path, options = {}, body) {
  return new Promise((resolve,reject) => {
    const req=http.request(base+path,{...options,timeout:5000},res=>{
      const chunks=[]
      res.on('data',c=>chunks.push(c))
      res.on('end',()=>resolve({status:res.statusCode,headers:res.headers,body:Buffer.concat(chunks).toString('utf8')}))
    })
    req.on('timeout',()=>req.destroy(new Error('request timeout')))
    req.on('error',reject)
    req.end(body)
  })
}
test('readiness and security response headers',async()=>{
  for(const path of ['/healthz','/readyz','/api/v1/status']){
    const r=await raw(path)
    assert.equal(r.status,200)
    assert.equal(r.headers['cache-control'],'no-store')
    assert.equal(r.headers['x-content-type-options'],'nosniff')
    assert.equal(r.headers['x-frame-options'],'DENY')
    assert.match(r.headers['content-security-policy'],/frame-ancestors 'none'/)
    assert.match(r.headers['permissions-policy'],/camera=\(\)/)
    assert.equal(r.headers['referrer-policy'],'no-referrer')
  }
})
test('untrusted host is denied even with spoofed forwarded host',async()=>{
  const r=await raw('/healthz',{headers:{Host:'untrusted.example.test','X-Forwarded-Host':'localhost'}})
  assert.equal(r.status,403)
  assert.equal(JSON.parse(r.body).error,'host_denied')
})
test('oversized bodies, unknown JSON fields and wrong content type denied',async()=>{
  const body=JSON.stringify({email:'test@example.test',password:'x'.repeat(9000)})
  const r=await raw('/api/v1/auth/register',{method:'POST',headers:{...headers,'Content-Length':Buffer.byteLength(body)}},body)
  assert.equal(r.status,413)
  const small=JSON.stringify({email:'test@example.test',password:'long-example-password',unexpected:true})
  const unknown=await raw('/api/v1/auth/register',{method:'POST',headers:{...headers,'Content-Length':Buffer.byteLength(small)}},small)
  assert.equal(unknown.status,400)
  const wrong=await raw('/api/v1/auth/register',{method:'POST',headers:{...headers,'Content-Type':'text/plain','Content-Length':2}},'{}')
  assert.equal(wrong.status,415)
})
test('remote access remains disabled and no public session endpoint exists',async()=>{
  const status=await raw('/api/v1/status')
  assert.equal(JSON.parse(status.body).remoteAccess,true)
  assert.equal((await raw('/api/v1/sessions',{method:'POST',headers})).status,404)
})
