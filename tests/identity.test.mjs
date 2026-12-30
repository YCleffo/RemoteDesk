import test from 'node:test'
import assert from 'node:assert/strict'
import { randomBytes, randomUUID } from 'node:crypto'

const base = process.env.REMOTEDESK_TEST_URL
if (process.env.GITHUB_ACTIONS !== 'true' || process.env.REMOTEDESK_TEST_PROJECT !== 'remotedesk-ci' || base !== 'http://127.0.0.1:18780') throw new Error('CI-only integration fixture')
async function call(path, { method = 'GET', body, cookie, token, origin, guard = true } = {}) {
  const headers = {}
  if (guard) headers['X-RemoteDesk-Request'] = '1'
  if (body !== undefined) headers['Content-Type'] = 'application/json'
  if (cookie) headers.Cookie = cookie
  if (token) headers.Authorization = 'Bearer ' + token
  if (origin) headers.Origin = origin
  const res = await fetch(base + '/api/v1' + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(15000) })
  return { status: res.status, cookie: res.headers.get('set-cookie')?.split(';')[0], rawCookie: res.headers.get('set-cookie'), body: res.status === 204 ? null : await res.json() }
}
async function account() {
  const email = randomUUID() + '@example.test'
  const password = 'Test-only-long-passphrase-' + randomUUID().slice(0,8)
  const r = await call('/auth/register', { method:'POST', body:{email,password} })
  assert.equal(r.status, 200)
  assert.match(r.rawCookie, /HttpOnly/i)
  assert.match(r.rawCookie, /SameSite=Strict/i)
  assert.ok(r.cookie)
  return {email,password,cookie:r.cookie}
}
test('R1 identity, enrollment, ownership, scoped grants, revocation', async () => {
  assert.equal((await call('/devices')).status,401)
  assert.equal((await call('/auth/register',{method:'POST',body:{email:'a@example.test',password:'long-example-password'},guard:false})).status,403)
  assert.equal((await call('/auth/register',{method:'POST',body:{email:'a@example.test',password:'long-example-password'},origin:'https://untrusted.example'})).status,403)
  assert.equal((await call('/auth/register',{method:'POST',body:{email:'broken',password:'short'}})).status,400)
  const a=await account(), b=await account()
  assert.equal((await call('/auth/me',{cookie:a.cookie})).body.email,a.email)
  assert.equal((await call('/auth/login',{method:'POST',body:{email:a.email,password:'incorrect-long-password'}})).status,401)
  const login=await call('/auth/login',{method:'POST',body:{email:a.email,password:a.password}})
  assert.equal(login.status,200)
  const cookie=a.cookie
  const previous=await call('/enrollments',{method:'POST',cookie})
  assert.equal(previous.status,201)
  const enroll=await call('/enrollments',{method:'POST',cookie})
  assert.equal((await call('/enrollments/'+previous.body.id,{method:'DELETE',cookie})).status,404)
  assert.equal(enroll.status,201)
  assert.equal((await call('/enrollments/'+enroll.body.id,{method:'DELETE',cookie:b.cookie})).status,404)
  const claims=await Promise.all([1,2].map(()=>call('/devices/claim',{method:'POST',body:{code:enroll.body.code,name:'Test PC'}})))
  assert.deepEqual(claims.map(x=>x.status).sort(),[201,401])
  const device=claims.find(x=>x.status===201).body
  assert.ok(device.deviceToken)
  assert.equal((await call('/agent/me',{token:device.deviceToken})).body.id,device.id)
  assert.equal((await call('/devices',{cookie:b.cookie})).body.length,0)
  const devices=await call('/devices',{cookie})
  assert.equal(devices.body.length,1)
  assert.equal(devices.body[0].id,device.id)
  assert.equal('deviceToken' in devices.body[0],false)
  assert.equal((await call('/devices/'+device.id,{method:'DELETE',cookie:b.cookie})).status,404)
  assert.equal((await call('/grants',{method:'POST',cookie:b.cookie,body:{deviceId:device.id,scope:'control'}})).status,404)
  assert.equal((await call('/grants',{method:'POST',cookie,body:{deviceId:device.id,scope:'admin'}})).status,400)
  const grant=await call('/grants',{method:'POST',cookie,body:{deviceId:device.id,scope:'view'}})
  assert.equal(grant.status,201)
  assert.equal(grant.body.active,true)
  assert.ok(Date.parse(grant.body.expiresAt)-Date.now()<=125000)
  const fingerprint = Array.from({length:32}, () => 'AA').join(':')
  const sdp = [
    'v=0', 'o=- 1234 1 IN IP4 0.0.0.0', 's=-', 't=0 0',
    'm=application 9 UDP/DTLS/SCTP webrtc-datachannel', 'c=IN IP4 0.0.0.0',
    'a=mid:0', 'a=ice-ufrag:synthetic', 'a=ice-pwd:synthetic-ice-password',
    'a=fingerprint:sha-256 ' + fingerprint, 'a=setup:actpass', 'a=sctp-port:5000', ''
  ].join('\r\n')
  const answer = sdp.replace('a=setup:actpass','a=setup:active')
  const signalPath = '/signaling/'+grant.body.id
  const agentSignal = '/agent/signaling/'+grant.body.id
  assert.equal((await call(signalPath)).status,401)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie:b.cookie,body:{sdp}})).status,404)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie:login.cookie,body:{sdp}})).status,404)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie,body:{sdp:sdp.replace('m=application','m=video')}})).status,400)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie,body:{sdp}})).status,201)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie,body:{sdp}})).status,409)
  assert.equal((await call(agentSignal)).status,401)
  assert.equal((await call(agentSignal,{token:device.deviceToken})).body.offer,sdp)
  assert.equal((await call(agentSignal+'/answer',{method:'POST',token:device.deviceToken,body:{sdp:answer,approved:false}})).status,403)
  // Long-poll timeout and cancellation are limited to the currently authorized grant.
  const waiting = call('/signaling/'+grant.body.id+'?wait=answer',{cookie})
  const waitStart = Date.now()
  assert.equal((await waiting).status,204)
  assert.ok(Date.now()-waitStart >= 3000 && Date.now()-waitStart < 10000)
  const pending = call('/signaling/'+grant.body.id+'?wait=answer',{cookie})
  assert.equal((await call(agentSignal+'/answer',{method:'POST',token:device.deviceToken,body:{sdp:answer,approved:true}})).status,200)
  const answered = await pending
  assert.equal(answered.status,200)
  assert.equal(answered.body.answer,answer)

  assert.equal((await call(agentSignal+'/answer',{method:'POST',token:device.deviceToken,body:{sdp:answer,approved:true}})).status,409)
  assert.equal((await call(signalPath,{cookie})).body.answer,answer)
  assert.equal((await call(signalPath,{cookie:b.cookie})).status,404)
  assert.equal((await call(signalPath,{cookie:login.cookie})).status,404)
  assert.equal((await call(signalPath,{method:'DELETE',cookie})).status,204)
  assert.equal((await call(signalPath,{cookie})).status,404)
  assert.equal((await call(signalPath+'/offer',{method:'POST',cookie,body:{sdp}})).status,409)
  assert.equal((await call(agentSignal+'/answer',{method:'POST',token:device.deviceToken,body:{sdp:answer,approved:true}})).status,404)


  assert.equal((await call('/grants/'+grant.body.id,{method:'DELETE',cookie:b.cookie})).status,404)
  assert.equal((await call('/grants/'+grant.body.id,{method:'DELETE',cookie})).status,204)
  assert.equal((await call('/grants',{cookie})).body.find(g=>g.id===grant.body.id).active,false)
  assert.equal((await call(signalPath,{cookie})).status,404)
  assert.equal((await call(agentSignal,{token:device.deviceToken})).status,404)
  const other=await call('/grants',{method:'POST',cookie,body:{deviceId:device.id,scope:'control'}})
  assert.equal(other.status,201)
  assert.equal((await call('/signaling/'+other.body.id+'/offer',{method:'POST',cookie,body:{sdp}})).status,201)
  const abandoned=await call('/enrollments',{method:'POST',cookie})
  assert.equal(abandoned.status,201)
  const invalidatedWait = call('/signaling/'+other.body.id+'?wait=answer',{cookie})
  await new Promise(resolve => setTimeout(resolve,300))
  assert.equal((await call('/auth/logout',{method:'POST',cookie})).status,204)
  assert.equal((await invalidatedWait).status,401)
  assert.equal((await call('/devices/claim',{method:'POST',body:{code:abandoned.body.code,name:'Logged out'}})).status,401)
  assert.equal((await call('/auth/me',{cookie})).status,401)
  assert.equal((await call('/agent/signaling/'+other.body.id,{token:device.deviceToken})).status,404)
  assert.equal((await call('/grants',{cookie:login.cookie})).body.find(g=>g.id===other.body.id).active,false)
  const fresh=await call('/grants',{method:'POST',cookie:login.cookie,body:{deviceId:device.id,scope:'control'}})
  assert.equal(fresh.status,201)
  assert.equal((await call('/signaling/'+fresh.body.id+'/offer',{method:'POST',cookie:login.cookie,body:{sdp}})).status,201)
  assert.equal((await call('/devices/'+device.id,{method:'DELETE',cookie:login.cookie})).status,204)
  assert.equal((await call('/agent/me',{token:device.deviceToken})).status,401)
  assert.equal((await call('/signaling/'+fresh.body.id,{cookie:login.cookie})).status,404)
  assert.equal((await call('/agent/signaling/'+fresh.body.id,{token:device.deviceToken})).status,401)
  assert.equal((await call('/grants',{cookie:login.cookie})).body.find(g=>g.id===fresh.body.id).active,false)
  assert.equal((await call('/grants',{method:'POST',cookie:login.cookie,body:{deviceId:device.id,scope:'view'}})).status,404)
  const canceled=await call('/enrollments',{method:'POST',cookie:login.cookie})
  assert.equal((await call('/enrollments/'+canceled.body.id,{method:'DELETE',cookie:login.cookie})).status,204)
  assert.equal((await call('/devices/claim',{method:'POST',body:{code:canceled.body.code,name:'Canceled'}})).status,401)
  assert.equal((await call('/status')).body.remoteAccess,true)
})

test('attended desktop signaling, lease and revocation use the existing identity boundary', { timeout: 20000 }, async () => {
  const owner = await account(), stranger = await account()
  const cookie = owner.cookie
  const post = (path, body, auth = {cookie}) => call(path, { method: 'POST', body, ...auth })
  async function device() {
    const enrollment = await post('/enrollments')
    assert.equal(enrollment.status, 201)
    const claim = await post('/devices/claim', { code: enrollment.body.code, name: 'Desktop fixture' }, {})
    assert.equal(claim.status, 201)
    return claim.body
  }
  const host = await device(), otherHost = await device()
  const agent = { token: host.deviceToken }, notThisAgent = { token: otherHost.deviceToken }
  const sdp = [
    'v=0','o=- 1 1 IN IP4 0.0.0.0','s=-','t=0 0',
    'm=video 9 UDP/TLS/RTP/SAVPF 102','c=IN IP4 0.0.0.0','a=mid:0','a=recvonly',
    'a=setup:actpass','a=ice-ufrag:synthetic','a=ice-pwd:synthetic-password',
    'a=fingerprint:sha-256 '+Array(32).fill('AA').join(':'),'a=rtpmap:102 H264/90000','',
  ].join('\r\n')
  const app = 'm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nc=IN IP4 0.0.0.0\r\na=sctp-port:5000\r\n'
  const body = { id: randomUUID(), deviceId: host.id, scope:'control', offer:sdp+app }
  const offer = '/desktop/'+body.id, answer = '/agent'+offer
  const acceptedSDP = (sdp+app).replace('a=recvonly','a=sendonly').replace('a=setup:actpass','a=setup:active')
  assert.equal((await post('/desktop',body,{cookie:stranger.cookie})).status,404)
  assert.equal((await post('/desktop',body)).body.error,'host_offline')
  assert.equal((await post('/agent/desktop',{},{})).status,401)
  assert.equal((await post('/agent/desktop',{},agent)).status,204)
  assert.equal((await call('/devices',{cookie})).body.find(d=>d.id===host.id).online,true)
  assert.equal((await post('/desktop',{...body,scope:'view'})).status,400)
  assert.equal((await post('/desktop',body)).status,201)
  assert.equal((await post('/desktop',body)).status,200)
  assert.equal((await post('/desktop',{...body,offer:body.offer.replace('o=- 1 1','o=- 2 1')})).status,409)
  assert.equal((await post('/desktop',{...body,id:randomUUID()})).body.error,'host_busy')
  assert.equal((await call('/signaling/'+body.id,{cookie})).status,404)
  assert.equal((await post(offer,{}, {cookie:stranger.cookie})).status,404)
  assert.equal((await post(answer,{answer:acceptedSDP},notThisAgent)).status,404)
  assert.equal((await post(offer,{answer:acceptedSDP})).status,400)
  assert.equal((await post(answer,{connected:true},agent)).status,409)
  assert.deepEqual((await call(offer+'/ice',{cookie})).body.iceServers,[])
  assert.equal((await call(offer+'/ice',{cookie:stranger.cookie})).status,404)
  const candidate = {candidate:'candidate:1 1 udp 123 192.0.2.1 5555 typ host',sdpMid:'0',sdpMLineIndex:0}
  assert.equal((await post(offer,{candidates:[candidate,candidate]})).body.phase,'awaiting-approval')
  const found = await post('/agent/desktop',{},agent)
  assert.equal(found.body.scope,'control')
  assert.equal(found.body.offer,body.offer)
  assert.deepEqual(found.body.candidates,[candidate])
  assert.equal(found.body.leaseMs,undefined)
  const approved = await post(answer,{answer:acceptedSDP},agent)
  assert.equal(approved.body.phase,'connecting')
  assert.ok(approved.body.leaseMs > 0 && approved.body.leaseMs <= 6000)
  assert.equal((await post(answer,{answer:acceptedSDP},agent)).status,200)
  assert.equal((await post(answer,{connected:true},agent)).body.phase,'active')
  assert.equal((await post(offer,{})).body.answer,acceptedSDP)
  assert.equal((await call('/grants/'+body.id,{method:'DELETE',cookie:stranger.cookie})).status,404)
  assert.equal((await call('/grants/'+body.id,{method:'DELETE',cookie})).status,204)
  assert.equal((await post(answer,{connected:true},agent)).status,404)
  assert.equal((await post('/desktop',body)).status,409)

  assert.equal((await post('/agent/desktop',{},agent)).status,204)
  const view = { id:randomUUID(), deviceId:host.id, scope:'view', offer:sdp }
  assert.equal((await post('/desktop',view)).status,201)
  assert.equal((await call('/agent/desktop/'+view.id,{method:'DELETE',...agent})).status,204)
  assert.equal((await call('/agent/desktop/'+view.id,{method:'DELETE',...agent})).status,204)
  assert.equal((await post('/desktop/'+view.id,{})).body.error,'desktop_denied')

  const data={list:true,read:true,clipboard:true}
  const files={...body,id:randomUUID(),data}
  const filesURL='/desktop/'+files.id
  assert.equal((await post('/desktop',files)).status,422)
  assert.equal((await post('/desktop',{...view,id:randomUUID(),data})).status,400)
  assert.equal((await post('/desktop',{...files,data:{write:true}})).status,400)
  assert.equal((await post('/agent/desktop',{dataVersion:1},agent)).status,204)
  assert.equal((await call('/devices',{cookie})).body.find(d=>d.id===host.id).dataVersion,1)
  const status=(await call('/agent/me',agent)).body
  assert.equal(status.online,true)
  assert.equal(status.dataVersion,1)
  assert.equal((await post('/desktop',files)).status,201)
  assert.equal((await post('/desktop',{...files,data:{list:true}})).status,409)
  assert.deepEqual((await post('/agent/desktop',{dataVersion:1},agent)).body.data,data)
  assert.equal((await post('/agent'+filesURL,{answer:acceptedSDP},agent)).status,403)
  assert.equal((await post('/agent'+filesURL,{answer:acceptedSDP,data:{...data,write:true}},agent)).status,403)
  assert.equal((await post('/agent'+filesURL,{answer:acceptedSDP,data},notThisAgent)).status,404)
  assert.deepEqual((await post('/agent'+filesURL,{answer:acceptedSDP,data},agent)).body.data,data)
  assert.equal((await post(filesURL,{data})).status,400)
  assert.deepEqual((await post(filesURL,{})).body.data,data)
  assert.equal((await call('/grants/'+files.id,{method:'DELETE',cookie})).status,204)
  assert.equal((await post('/agent'+filesURL,{connected:true},agent)).status,404)

  const capabilities={dataVersion:1,mediaVersion:1,monitorCount:2}
  const sound=sdp.slice(sdp.indexOf('m=video')).replace('m=video 9 UDP/TLS/RTP/SAVPF 102','m=audio 9 UDP/TLS/RTP/SAVPF 111')
    .replace('a=mid:0','a=mid:1').replace('a=rtpmap:102 H264/90000','a=rtpmap:111 opus/48000/2')
  const media = {...view,id:randomUUID(),offer:sdp+sound,audio:true,monitors:2,directOnly:true}
  const mediaURL='/desktop/'+media.id
  const playback=media.offer.replaceAll('a=recvonly','a=sendonly').replaceAll('a=setup:actpass','a=setup:active')
  assert.equal((await post('/agent/desktop',{...capabilities,monitorCount:9},agent)).status,400)
  assert.equal((await post('/agent/desktop',capabilities,agent)).status,204)
  assert.equal((await call('/devices',{cookie})).body.find(d=>d.id===host.id).monitorCount,2)
  assert.equal((await post('/desktop',{...media,audio:false})).status,400)
  assert.equal((await post('/desktop',{...media,monitors:3})).status,422)
  assert.equal((await post('/desktop',media)).status,201)
  assert.equal((await post('/desktop',{...media,monitors:0})).status,409)
  assert.equal((await post('/desktop',{...media,directOnly:false})).status,409)
  const pending=(await post('/agent/desktop',capabilities,agent)).body
  assert.equal(pending.directOnly,true)
  assert.equal(pending.mediaVersion,1)
  assert.equal(pending.audio,true)
  assert.equal(pending.monitors,2)
  assert.equal((await post('/agent'+mediaURL,{answer:playback,audio:true},agent)).status,403)
  assert.equal((await post('/agent'+mediaURL,{answer:playback,audio:true,monitors:2},agent)).status,200)
  assert.equal((await post('/agent'+mediaURL,{connected:true},agent)).status,200)
  assert.equal((await post(mediaURL,{monitor:2})).status,403)
  assert.equal((await post(mediaURL,{fps:120})).status,400)
  assert.equal((await post(mediaURL,{maxKbps:65535})).status,400)
  assert.equal((await post(mediaURL,{encoder:'hardware'})).status,400)
  assert.equal((await post('/agent'+mediaURL,{fps:20},agent)).status,400)
  assert.equal((await post(mediaURL,{monitor:1,quality:'economy',audioMuted:true,fps:24,maxKbps:750,software:true})).status,200)
  const switched=(await post('/agent'+mediaURL,{connected:true},agent)).body
  assert.equal(switched.monitor,1)
  assert.equal(switched.quality,'economy')
  assert.equal(switched.audioMuted,true)
  assert.equal(switched.fps,24)
  assert.equal(switched.maxKbps,750)
  assert.equal(switched.software,true)
  assert.equal((await post('/agent'+mediaURL,{connected:true,monitor:1,encoder:'software'},agent)).status,200)
  assert.equal((await post(mediaURL,{monitor:1})).body.encoder,'software')
  assert.equal((await call(mediaURL,{method:'DELETE',cookie})).status,204)
})

test('one row per installation, local browser lockout and owner-only cleanup', { timeout: 25000 }, async () => {
  const owner=await account(), stranger=await account(), cookie=owner.cookie
  const otherBrowser=await call('/auth/login',{method:'POST',body:{email:owner.email,password:owner.password}})
  assert.equal(otherBrowser.status,200)
  const post=(path,body,credentials={cookie})=>call(path,{method:'POST',body,...credentials})
  const remove=(path,c=cookie)=>call(path,{method:'DELETE',cookie:c})
  const installation=randomBytes(32).toString('hex')
  async function enroll(id, token) {
    const code=await post('/enrollments')
    assert.equal(code.status,201)
    const result=await post('/devices/claim',{code:code.body.code,name:'Same name',...(id ? {installation:id} : {})}, {token})
    assert.equal(result.status,201)
    return result.body
  }
  const legacy=await enroll()
  const first=await enroll(installation,legacy.deviceToken)
  assert.equal(first.id,legacy.id,'Legacy credential upgrades its own row')
  assert.equal((await call('/agent/me',{token:legacy.deviceToken})).status,401)
  const second=await enroll(installation)
  assert.equal(second.id,first.id,'Re-enrollment retains the device ID')
  assert.equal((await call('/agent/me',{token:first.deviceToken})).status,401)
  const namesake=await enroll(randomBytes(32).toString('hex'))
  assert.notEqual(namesake.id,second.id,'Names are not hardware identity')
  const agent={token:second.deviceToken}
  const denied=await post('/agent/browser-proof',{},agent)
  assert.equal(denied.status,200)
  assert.equal((await post('/browser/device',denied.body,{cookie:stranger.cookie})).status,404)
  const proof=await post('/agent/browser-proof',{},agent)
  assert.equal((await post('/browser/device',proof.body)).status,204)
  assert.equal((await post('/browser/device',proof.body)).status,404)
  assert.equal((await call('/devices',{cookie})).body.find(d=>d.id===second.id).local,true)
  assert.notEqual((await call('/devices',{cookie:otherBrowser.cookie})).body.find(d=>d.id===second.id).local,true)
  const offer=[
    'v=0','o=- 1 1 IN IP4 0.0.0.0','s=-','t=0 0','m=video 9 UDP/TLS/RTP/SAVPF 102',
    'c=IN IP4 0.0.0.0','a=mid:0','a=recvonly','a=setup:actpass','a=ice-ufrag:synthetic',
    'a=ice-pwd:synthetic-password','a=fingerprint:sha-256 '+Array(32).fill('AA').join(':'),'a=rtpmap:102 H264/90000','',
  ].join('\r\n')
  const desktop={id:randomUUID(),deviceId:second.id,scope:'view',offer}
  assert.equal((await post('/agent/desktop',{},agent)).status,204)
  assert.equal((await post('/desktop',desktop)).body.error,'local_device')
  assert.equal((await post('/desktop',desktop,{cookie:otherBrowser.cookie})).status,201)
  assert.equal((await remove('/grants/'+desktop.id+'/history')).status,409)
  assert.equal((await remove('/grants/'+desktop.id+'/history',stranger.cookie)).status,404)
  assert.equal((await remove('/desktop/'+desktop.id,otherBrowser.cookie)).status,204)
  assert.equal((await remove('/grants/'+desktop.id+'/history')).status,204)
  assert.equal((await call('/grants',{cookie})).body.some(g=>g.id===desktop.id),false)
  assert.equal((await post('/desktop',desktop,{cookie:otherBrowser.cookie})).status,409,'Hiding history must not allow replay')
  assert.equal((await remove('/devices/'+second.id+'/record')).status,404)
  assert.equal((await remove('/devices/'+second.id)).status,204)
  assert.equal((await remove('/devices/'+second.id+'/record',stranger.cookie)).status,404)
  assert.equal((await remove('/devices/'+second.id+'/record')).status,204)
  assert.deepEqual((await call('/devices',{cookie})).body.map(d=>d.id),[namesake.id])
})
