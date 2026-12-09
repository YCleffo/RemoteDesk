import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { readFile, mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve, extname } from 'node:path'

if (process.platform !== 'win32') throw new Error('Windows Chromium fixture')
const browser = [
  process.env.REMOTEDESK_TEST_BROWSER,
  join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'Microsoft','Edge','Application','msedge.exe'),
  join(process.env.ProgramFiles ?? 'C:\\Program Files','Google','Chrome','Application','chrome.exe'),
].find(p=>p&&existsSync(p))
if(!browser) throw new Error('Chromium not found')
const dist=resolve('apps/web/dist')
assert.ok(existsSync(join(dist,'index.html')), 'Build web first')
const dir=await mkdtemp(join(tmpdir(),'remotedesk-pwa-test-'))
const profile=join(dir,'profile')
const baselinePath='/_fixture_baseline/'
const csp="default-src 'self'; media-src 'self' blob:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
const mime={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.json':'application/json','.webmanifest':'application/manifest+json','.png':'image/png'}
let server,child,socket
let authenticated=false, mutations=0
let loginCount=0, logoutCount=0, prematurePrivateReads=0, bootCheckStarted=false, releaseBootCheck
const bootCheck = new Promise(resolve => { releaseBootCheck=resolve })
const account = { id:'synthetic-owner', email:'fixture@example.test' }
let desktopRequest, desktopEnded=false, desktopUpdates=0, desktopPhase='awaiting-approval'
const sleep=ms=>new Promise(r=>setTimeout(r,ms))
async function readJSON(req) {
  const chunks=[]; let size=0
  for await(const chunk of req){size+=chunk.length; assert.ok(size<=8192); chunks.push(chunk)}
  return JSON.parse(Buffer.concat(chunks).toString())
}
async function until(fn,ms=8000){
  const deadline=Date.now()+ms
  while(Date.now()<deadline){
    const value=await fn()
    if(value)return value
    await sleep(100)
  }
  throw new Error('Browser fixture condition timed out')
}
const pending=new Map()
let next=0
function cdp(method,params={}){
  const id=++next
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>{pending.delete(id);reject(new Error(method+' timeout'))},5000)
    pending.set(id,message=>{
      clearTimeout(timer)
      if(message.error) reject(new Error(method+': '+message.error.message))
      else resolve(message.result)
    })
    socket.send(JSON.stringify({id,method,params}))
  })
}
async function evaluate(expression){
  const r=await cdp('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true})
  if(r.exceptionDetails)throw new Error('Browser evaluation failed: '+expression)
  return r.result.value
}
async function cacheSnapshot(){
  return evaluate(`(async () => Promise.all((await caches.keys()).sort().map(async name => {
    const requests = await (await caches.open(name)).keys()
    return [name, requests.map(request => request.method + ' ' + request.url).sort()]
  })))()`)
}
try {
  server=createServer(async(req,res)=>{
    try{
      const path=new URL(req.url,'http://127.0.0.1').pathname
      res.setHeader('Cache-Control','no-store')
      if(path===baselinePath && req.method==='GET'){
        res.writeHead(200,{'Content-Type':'text/html; charset=utf-8','Content-Security-Policy':csp})
        return res.end('<!doctype html><title>Browser fixture baseline</title>')
      }
      if(path===baselinePath+'sw.js' && req.method==='GET'){
        res.writeHead(200,{'Content-Type':'text/javascript','Content-Security-Policy':csp})
        return res.end(`self.addEventListener('activate', event => event.waitUntil(self.clients.claim()))`)
      }
      if(path==='/api/v1/status'){
        res.setHeader('Content-Type','application/json')
        return res.end(JSON.stringify({service:'remotedesk',status:'ok',stage:'desktop',remoteAccess:true}))
      }
      if(path==='/api/v1/auth/me' && !bootCheckStarted){
        bootCheckStarted=true
        await Promise.race([bootCheck,sleep(7000)])
      }
      if(path==='/api/v1/auth/login' && req.method==='POST'){
        loginCount++
        assert.equal(req.headers['x-remotedesk-request'],'1')
        const {email,password}=await readJSON(req)
        res.setHeader('Content-Type','application/json')
        if(email!==account.email || password!=='fixture-valid-password'){
          res.writeHead(401);return res.end('{"error":"invalid_credentials"}')
        }
        authenticated=true
        return res.end(JSON.stringify(account))
      }
      if(path==='/api/v1/auth/logout' && req.method==='POST'){
        logoutCount++
        authenticated=false
        res.writeHead(204); return res.end()
      }
      if(authenticated && path==='/api/v1/desktop' && req.method==='POST'){
        mutations++
        assert.equal(req.headers['x-remotedesk-request'],'1')
        desktopRequest=await readJSON(req)
        res.writeHead(201,{'Content-Type':'application/json'}); return res.end(JSON.stringify({id:desktopRequest.id}))
      }
      if (desktopRequest && path === '/api/v1/desktop/'+desktopRequest.id+'/ice' && req.method==='GET') {
        res.writeHead(200,{'Content-Type':'application/json'}); return res.end('{"iceServers":[]}')
      }
      if (desktopRequest && path === '/api/v1/desktop/'+desktopRequest.id) {
        mutations++
        assert.equal(req.headers['x-remotedesk-request'],'1')
        if(req.method==='DELETE') {desktopEnded=true;res.writeHead(204);return res.end()}
        if(req.method==='POST'){
          desktopUpdates++; req.resume()
          if(desktopPhase==='revoked') {res.writeHead(404,{'Content-Type':'application/json'});return res.end('{"error":"desktop_ended"}')}
          const connected=desktopPhase==='active' ? {answer:'synthetic-answer',leaseMs:6000} : {}
          res.writeHead(200,{'Content-Type':'application/json'});return res.end(JSON.stringify({id:desktopRequest.id,scope:desktopRequest.scope,phase:desktopPhase,...connected}))
        }
      }
      if(path.startsWith('/api/') && req.method!=='GET') { mutations++; res.writeHead(405); return res.end() }
      if(authenticated && ['/api/v1/auth/me','/api/v1/devices','/api/v1/grants'].includes(path)){
        res.setHeader('Content-Type','application/json')
        const data = path.endsWith('/me') ? account : path.endsWith('/devices') ? [
          {id:'synthetic-active',name:'Fixture PC',createdAt:'2026-01-01T00:00:00Z',revoked:false},
          {id:'synthetic-revoked',name:'Revoked PC',createdAt:'2026-01-01T00:00:00Z',revoked:true}
        ] : []
        return res.end(JSON.stringify(data))
      }
      if(!authenticated && ['/api/v1/devices','/api/v1/grants'].includes(path)) prematurePrivateReads++
      if(path.startsWith('/api/')){
        res.writeHead(401,{'Content-Type':'application/json'})
        return res.end('{"error":"unauthenticated"}')
      }
      if(req.method!=='GET'||(!['/','/sw.js','/manifest.webmanifest'].includes(path)&&!/^\/(assets|icons)\/[A-Za-z0-9._-]+$/.test(path))){res.writeHead(404);return res.end()}
      const file=join(dist,path==='/'?'index.html':path.slice(1))
      const bytes=await readFile(file)
      res.setHeader('Content-Security-Policy',csp)
      res.setHeader('Content-Type',mime[extname(file)]??'application/octet-stream')
      res.end(bytes)
    }catch{res.writeHead(404).end()}
  })
  server.requestTimeout=5000
  await new Promise((ok,no)=>{server.once('error',no);server.listen(0,'127.0.0.1',ok)})
  const url='http://127.0.0.1:'+server.address().port
  child=spawn(browser,['--headless=new','--disable-gpu','--disable-background-networking','--disable-extensions','--disable-sync','--no-first-run','--no-default-browser-check','--no-proxy-server','--remote-debugging-port=0','--user-data-dir='+profile,url+baselinePath],{windowsHide:true,stdio:'ignore'})
  let launchError
  child.once('error',e=>{launchError=e})
  const port=await until(async()=>{
    if(launchError) throw launchError
    try{return (await readFile(join(profile,'DevToolsActivePort'),'utf8')).split(/\r?\n/)[0]}catch{return null}
  },15000)
  const tab=await until(async()=>{
    try{return (await (await fetch('http://127.0.0.1:'+port+'/json/list',{signal:AbortSignal.timeout(1000)})).json()).find(x=>x.type==='page'&&x.url.startsWith(url))}catch{return null}
  })
  socket=new WebSocket(tab.webSocketDebuggerUrl)
  await new Promise((ok,no)=>{
    const t=setTimeout(()=>no(new Error('CDP socket timeout')),5000)
    socket.addEventListener('open',()=>{clearTimeout(t);ok()},{once:true})
    socket.addEventListener('error',()=>{clearTimeout(t);no(new Error('CDP socket error'))},{once:true})
  })
  socket.addEventListener('message',e=>{
    const msg=JSON.parse(e.data)
    if(pending.has(msg.id)){const fn=pending.get(msg.id);pending.delete(msg.id);fn(msg)}
  })
  // Run a worker that never caches, in a separate scope on the same origin, before loading RemoteDesk.
  // A local browser/filter may add storage when it sees a worker, not on a plain HTML page.
  await until(()=>evaluate("document.readyState === 'complete' && document.title === 'Browser fixture baseline'"))
  await evaluate(`navigator.serviceWorker.register(${JSON.stringify(baselinePath+'sw.js')}).then(() => true)`)
  await until(()=>evaluate("navigator.serviceWorker.controller?.state === 'activated'"))
  const baseline=await cacheSnapshot()
  assert.equal(await evaluate('navigator.serviceWorker.ready.then(registration => registration.unregister())'),true)
  await cdp('Page.navigate',{url:url+'/#viewer'})
  await until(()=>bootCheckStarted)
  await until(()=>evaluate("!!document.querySelector('.auth-panel form')"))
  const workspaceHidden="!document.querySelector('.navigation,.viewer-panel,.data-tools') && document.querySelector('.app-header').getClientRects().length===0"
  assert.equal(await evaluate(workspaceHidden),true,'Protected workspace must not render while restoring a session')
  assert.equal(await evaluate("document.querySelector('.auth-panel button[type=submit]').disabled"),true)
  releaseBootCheck()
  await until(()=>evaluate("document.querySelector('.auth-panel button[type=submit]')?.disabled===false"))
  const appWorker="navigator.serviceWorker.controller?.state === 'activated' && navigator.serviceWorker.controller.scriptURL === location.origin + '/sw.js'"
  await until(()=>evaluate(appWorker))
  assert.deepEqual(await cacheSnapshot(),baseline,'RemoteDesk must not create or change cache entries on startup')
  for(const width of [1280,390,320]){
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    const controlHeight=width > 760 ? 36 : 44
    const login=await evaluate(`(() => {
      const card=document.querySelector('.auth-panel').getBoundingClientRect();
      const fields=[...document.querySelectorAll('.auth-panel input,.auth-panel button')].map(e=>e.getBoundingClientRect().height);
      const rows=[...document.querySelectorAll('.auth-actions button')].map(e=>e.getBoundingClientRect().top);
      return {width:card.width,height:card.height,centered:Math.abs(card.left-(document.documentElement.clientWidth-card.right))<0.5,fields,sideBySide:rows[0]===rows[1]};
    })()`)
    assert.ok(login.centered && login.width <= 408 && login.height <= (width > 760 ? 295 : 340),'Compact auth card at '+width+': '+JSON.stringify(login))
    assert.equal(login.fields.length,4)
    assert.ok(login.fields.every(h=>h===controlHeight),'Mismatched login heights at '+width+': '+login.fields)
    assert.equal(login.sideBySide,width>360,'Auth action layout at '+width)
    await evaluate("document.querySelector('.auth-actions button[type=button]').click()")
    assert.equal(await evaluate("document.querySelector('.auth-panel input[type=password]').minLength"),12)
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Registration overflow at '+width)
    await evaluate("document.querySelector('.auth-actions button[type=button]').click()")
  }

  await evaluate("location.hash='#diagnostics'")
  assert.equal(await evaluate(workspaceHidden),true,'Diagnostics deep link must show only the login screen')
  await evaluate("location.hash='#viewer'")
  const submitLogin = password => evaluate(`(() => {
    const form=document.querySelector('.auth-panel form');
    for(const [type,value] of [['email',${JSON.stringify(account.email)}],['password',${JSON.stringify(password)}]]) {
      const input=form.querySelector('input[type='+type+']'); input.value=value;
      input.dispatchEvent(new Event('input',{bubbles:true}));
    }
    form.requestSubmit();
  })()`)
  await submitLogin('fixture-wrong-password')
  await until(()=>evaluate("!!document.querySelector('.auth-panel [role=alert]')"))
  assert.equal(await evaluate(workspaceHidden),true)
  assert.equal(prematurePrivateReads,0)
  await submitLogin('fixture-valid-password')
  await until(()=>evaluate("document.querySelector('h1')?.textContent==='Просмотр'"))
  assert.equal(loginCount,2)
  assert.equal(await evaluate("location.hash==='#viewer' && !document.querySelector('.auth-panel')"),true)
  console.log('AUTH_GATE_PASS: checking session, protected links, failed login, and authenticated destination')

  for(const width of [1280,390,320]){
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    const controlHeight=width > 760 ? 36 : 44
    assert.ok(await evaluate(`[...document.querySelectorAll('.navigation a,.header-tools .tag')].every(e=>e.getBoundingClientRect().height===${controlHeight})`),'Mismatched navigation heights at '+width)
    await evaluate("location.hash='#viewer'")
    await until(()=>evaluate("document.querySelector('h1')?.textContent==='Просмотр'"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Viewer overflow at '+width)
    assert.equal(await evaluate("document.querySelector('.viewer-surface h3')?.textContent"),'Нет видеопотока')
    assert.ok(await evaluate("document.querySelector('.viewer-surface').getBoundingClientRect().height<160"),'Oversized empty viewer at '+width)
    await evaluate("document.querySelector('.viewer-local > button').click()")
    await until(()=>evaluate("!!document.querySelector('.practice-surface')"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Practice overflow at '+width)
    assert.equal(await evaluate("document.querySelectorAll('.practice-modes button').length"),4)
    await evaluate("(() => {const e=document.querySelector('.practice-surface'),r=e.getBoundingClientRect(); e.dispatchEvent(new PointerEvent('pointermove',{isPrimary:true,pointerType:'mouse',clientX:r.left+r.width*.75,clientY:r.top+r.height*.25}));})()")
    await until(()=>evaluate("parseFloat(document.querySelector('.practice-cursor').style.left)>70"))
    await evaluate("document.querySelector('.practice-modes button:last-child').click()")
    await until(()=>evaluate("document.querySelector('.practice-modes button:last-child').getAttribute('aria-pressed')==='true'"))
    await evaluate("(() => {const e=document.querySelector('.practice-surface'),r=e.getBoundingClientRect(); e.dispatchEvent(new PointerEvent('pointermove',{isPrimary:true,pointerType:'mouse',clientX:r.left+r.width*.75,clientY:r.top+r.height*.25}));})()")
    assert.equal(await evaluate("document.querySelector('.practice-cursor').style.left"),'50%')
    assert.equal(await evaluate("document.querySelector('.viewer-surface h3').textContent"),'Нет видеопотока')
    await evaluate("location.hash='#diagnostics'")
    await until(()=>evaluate("document.querySelector('h1')?.textContent==='Диагностика'"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Diagnostics overflow at '+width)
    assert.ok(await evaluate(`[...document.querySelectorAll('.content button,.data-tool input')].every(e=>e.getBoundingClientRect().height===${controlHeight})`),'Mismatched diagnostic control heights at '+width)
    await evaluate("location.hash='#devices'")
    await until(()=>evaluate("!!document.querySelector('#devices-title')"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Devices overflow at '+width)
  }
  console.log('PWA_LAYOUT_PASS: compact login and viewer, uniform 36/44 px controls, layouts at 1280/390/320 CSS px')
  // The same synthetic session is restored across reload; no real account, grant or media.
  await cdp('Page.navigate',{url:url+'/#devices'})
  await cdp('Page.reload',{ignoreCache:false})
  await until(()=>evaluate("!!Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Открыть рабочий стол')"))
  await evaluate("Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Открыть рабочий стол').click()")
  await until(()=>evaluate("document.querySelector('.viewer-device select')?.value==='synthetic-active'"))
  assert.equal(await evaluate("Array.from(document.querySelectorAll('.viewer-device option')).some(o=>o.value==='synthetic-revoked')"),false)
  assert.equal(await evaluate("document.querySelector('.viewer-surface h3').textContent"),'Нет видеопотока')
  assert.equal(await evaluate("document.querySelector('h1').textContent"),'Просмотр')
  assert.ok(await evaluate("[...document.querySelectorAll('.viewer-fields select,.viewer-actions button,.viewer-actions .check-option')].every(e=>e.getBoundingClientRect().height===44)"),'Mismatched viewer action heights')
  assert.equal(mutations,0,'Viewer navigation must not create grants')
  await evaluate("document.querySelector('.viewer-device .primary').click()")
  await until(()=>desktopUpdates>0)
  assert.equal(desktopRequest.deviceId,'synthetic-active')
  assert.equal(desktopRequest.scope,'view')
  assert.match(desktopRequest.offer,/m=video /)
  assert.doesNotMatch(desktopRequest.offer,/m=application /)
  await until(()=>evaluate("document.querySelector('.viewer-panel [role=status]')?.textContent.includes('Ожидается подтверждение')"))
  await evaluate("Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Завершить сеанс').click()")
  await until(()=>desktopEnded)
  assert.equal(await evaluate("!!document.querySelector('.viewer-panel video')"),false)
  console.log('VIEWER_DEVICE_PASS: no mutations on navigation; explicit view-only request, pending consent and cancellation against synthetic API')

  // A fake peer supplies known stats only for this UI check, after the real browser offer test.
  desktopPhase='active'; desktopEnded=false
  await until(()=>evaluate("document.querySelector('.viewer-device .primary')?.disabled === false"))
  await evaluate(`(() => { window.RTCPeerConnection = class {
    constructor() { this.connectionState='new'; this.remoteDescription=null }
    addTransceiver() { return {setCodecPreferences(){}} }
    createOffer() { return Promise.resolve({type:'offer',sdp:'synthetic-offer'}) }
    setConfiguration() {}
    setLocalDescription() { return Promise.resolve() }
    setRemoteDescription(answer) { this.remoteDescription=answer; this.connectionState='connected'; this.onconnectionstatechange?.(); return Promise.resolve() }
    close() { this.connectionState='closed' }
    getStats() {
      const entries=[
        {id:'media',type:'transport',selectedCandidatePairId:'pair'},
        {id:'pair',type:'candidate-pair',localCandidateId:'local',remoteCandidateId:'remote',currentRoundTripTime:0.024},
        {id:'local',type:'local-candidate',candidateType:'relay',relayProtocol:'tls',address:'192.0.2.10'},
        {id:'remote',type:'remote-candidate',candidateType:'host'},
        {id:'video',type:'inbound-rtp',kind:'video',transportId:'media',codecId:'codec',frameWidth:1280,frameHeight:720},
        {id:'codec',type:'codec',mimeType:'video/H264'},
      ]; return Promise.resolve(new Map(entries.map(entry=>[entry.id,entry])))
    }
  }; return true })()`)
  await evaluate("document.querySelector('.viewer-device .primary').click()")
  await until(()=>evaluate("document.querySelector('.viewer-stats dl')?.textContent.includes('24 мс')"))
  await evaluate("document.querySelector('.viewer-stats summary').click()")
  assert.equal(await evaluate("document.querySelector('.viewer-stats').open"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('МаршрутTURN')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('Браузер → TURNTLS')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('1280 × 720')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('192.0.2.10')"),false)
  assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Statistics overflow at 320 CSS pixels')
  desktopPhase='revoked'
  await until(()=>desktopEnded)
  await until(()=>evaluate("!document.querySelector('.viewer-stats')"))
  console.log('VIEWER_STATS_PASS: 320 CSS px, synthetic selected ICE route/RTT/size, clears on simulated revocation')

  await evaluate("location.hash='#devices'")
  await until(()=>evaluate("!!document.querySelector('#devices-title')"))
  await evaluate("Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='Выйти').click()")
  await until(()=>evaluate("!!document.querySelector('.auth-panel form')"))
  assert.equal(logoutCount,1)
  assert.equal(await evaluate(workspaceHidden),true,'Logout must remove the private workspace')
  await evaluate("location.hash='#diagnostics'")
  await cdp('Page.reload',{ignoreCache:false})
  await until(()=>evaluate("document.querySelector('.auth-panel button[type=submit]')?.disabled===false"))
  assert.equal(await evaluate(workspaceHidden),true)
  await until(()=>evaluate(appWorker))

  server.closeAllConnections()
  await new Promise(resolve=>server.close(resolve))
  server=undefined
  await cdp('Page.navigate',{url:url+'/'})
  await until(()=>evaluate("document.querySelector('h1')?.textContent==='Нет подключения'"))
  assert.equal(await evaluate("!!document.querySelector('form')"),false)
  assert.deepEqual(await cacheSnapshot(),baseline,'RemoteDesk must not create or change cache entries, including offline')
  console.log('PWA_BROWSER_PASS: 1280/390/320 CSS px, anonymous routes, unchanged Cache Storage, offline fallback')
}finally{
  releaseBootCheck()
  socket?.close()
  if(child?.pid)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true,stdio:'ignore',timeout:5000})
  // Chromium may outlive its launcher; match only this invocation's profile.
  const cleanup=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',"$p=$env:REMOTEDESK_OWNED_PROFILE; if(!$p){exit 1}; Get-CimInstance Win32_Process -Filter \"Name='msedge.exe' OR Name='chrome.exe'\" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($p) } | ForEach-Object { Stop-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }"],{env:{...process.env,REMOTEDESK_OWNED_PROFILE:profile},windowsHide:true,stdio:'ignore',timeout:10000})
  if(server){server.closeAllConnections();await new Promise(r=>server.close(r))}
  await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:200})
  if(cleanup.error||cleanup.status!==0)throw new Error('Owned Chromium cleanup failed')
}
