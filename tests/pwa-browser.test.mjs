import { stopBrowserProfile } from './browser-profile.mjs'
import assert from 'node:assert/strict'
import { checkThemes, checkControls, checkSettings, checkButtonLayout } from './viewer-controls.mjs'
import { buildContract, openExchange } from './exchange-browser.mjs'
import { localHTTPS } from './local-origin.mjs'
import { createHash } from 'node:crypto'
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
const dist=resolve(process.env.REMOTEDESK_WEB_DIST ?? 'apps/web/dist')
const exchangeOnly=process.argv.includes('--exchange-only')
const withExchange=process.argv.includes('--exchange') || exchangeOnly
assert.ok(existsSync(join(dist,'index.html')), 'Build web first')
const dir=await mkdtemp(join(tmpdir(),'remotedesk-pwa-test-'))
const profile=join(dir,'profile')
// Include the boundaries where the toolbar, form and touch targets change.
// Leave the narrow profile case at 320px for the next session checks.
const layoutWidths=[1280,1021,761,651,501,390,360,280,320]
const baselinePath='/_fixture_baseline/'
const csp="default-src 'self'; media-src 'self' blob:; img-src 'self' blob:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
const mime={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.json':'application/json','.webmanifest':'application/manifest+json','.png':'image/png'}
let server,child,socket,exchange
let authenticated=false, mutations=0
let loginCount=0, logoutCount=0, prematurePrivateReads=0, bootCheckStarted=false, releaseBootCheck
const bootCheck = new Promise(resolve => { releaseBootCheck=resolve })
const account = { id:'synthetic-owner', email:'fixture@example.test' }
let desktopRequest, desktopEnded=false, desktopUpdates=0, desktopPhase='awaiting-approval'
const localProof = 'a'.repeat(43)
let markedLocal=false, historyHidden=false, revokedDeleted=false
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
async function startFixture() {
  if(withExchange)buildContract(dir)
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
        res.setHeader('X-RemoteDesk-Registration', logoutCount ? 'disabled' : 'enabled')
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
      if(authenticated && path==='/api/v1/browser/device' && req.method==='POST'){
        assert.deepEqual(await readJSON(req),{proof:localProof}); markedLocal=true
        res.writeHead(204); return res.end()
      }
      if(authenticated && path==='/api/v1/grants/old-session/history' && req.method==='DELETE'){
        historyHidden=true; res.writeHead(204); return res.end()
      }
      if(authenticated && path==='/api/v1/devices/synthetic-revoked/record' && req.method==='DELETE'){
        revokedDeleted=true; res.writeHead(204); return res.end()
      }
      if(authenticated && path==='/api/v1/desktop' && req.method==='POST'){
        mutations++
        assert.equal(req.headers['x-remotedesk-request'],'1')
        desktopRequest=await readJSON(req)
        if(exchange) exchange.prepare(desktopRequest)
        res.writeHead(201,{'Content-Type':'application/json'}); return res.end(JSON.stringify({id:desktopRequest.id,directOnly:desktopRequest.directOnly,data:desktopRequest.data,audio:desktopRequest.audio,monitors:desktopRequest.monitors}))
      }
      if (desktopRequest && path === '/api/v1/desktop/'+desktopRequest.id+'/ice' && req.method==='GET') {
        res.writeHead(200,{'Content-Type':'application/json'}); return res.end('{"iceServers":[]}')
      }
      if (desktopRequest && path === '/api/v1/desktop/'+desktopRequest.id) {
        mutations++
        assert.equal(req.headers['x-remotedesk-request'],'1')
        if(req.method==='DELETE') {desktopEnded=true;res.writeHead(204);return res.end()}
        if(req.method==='POST'){
          desktopUpdates++
          if(exchange) return await exchange.snapshot(await readJSON(req),res)
          req.resume()
          if(desktopPhase==='revoked') {res.writeHead(404,{'Content-Type':'application/json'});return res.end('{"error":"desktop_ended"}')}
          const connected=desktopPhase==='active' ? {answer:'synthetic-answer',leaseMs:6000} : {}
          res.writeHead(200,{'Content-Type':'application/json'});return res.end(JSON.stringify({id:desktopRequest.id,directOnly:desktopRequest.directOnly,scope:desktopRequest.scope,phase:desktopPhase,...connected}))
        }
      }
      if(path.startsWith('/api/') && req.method!=='GET') { mutations++; res.writeHead(405); return res.end() }
      if(authenticated && ['/api/v1/auth/me','/api/v1/devices','/api/v1/grants'].includes(path)){
        res.setHeader('Content-Type','application/json')
        const data = path.endsWith('/me') ? account : path.endsWith('/devices') ? [
          {id:'synthetic-active',name:'Fixture PC',createdAt:'2026-01-01T00:00:00Z',revoked:false,dataVersion:1,mediaVersion:1,monitorCount:2},
          {id:'synthetic-local',name:'This PC',createdAt:'2026-01-01T00:00:00Z',revoked:false,local:markedLocal},
          ...(!revokedDeleted ? [{id:'synthetic-revoked',name:'Revoked PC',createdAt:'2026-01-01T00:00:00Z',revoked:true}] : [])
        ] : historyHidden ? [] : [{id:'old-session',deviceId:'synthetic-active',scope:'view',active:false,expiresAt:'2026-01-01T00:00:00Z'}]
        return res.end(JSON.stringify(data))
      }
      if(!authenticated && ['/api/v1/devices','/api/v1/grants'].includes(path)) prematurePrivateReads++
      if(path.startsWith('/api/')){
        res.writeHead(401,{'Content-Type':'application/json'})
        return res.end('{"error":"unauthenticated"}')
      }
      if(req.method!=='GET'||(!['/','/theme.js','/sw.js','/manifest.webmanifest'].includes(path)&&!/^\/(assets|icons)\/[A-Za-z0-9._-]+$/.test(path))){res.writeHead(404);return res.end()}
      const file=join(dist,path==='/'?'index.html':path.slice(1))
      const bytes=await readFile(file)
      res.setHeader('Content-Security-Policy',csp)
      res.setHeader('Content-Type',mime[extname(file)]??'application/octet-stream')
      res.end(bytes)
    }catch{res.writeHead(404).end()}
  })
  server.requestTimeout=5000
  await new Promise((ok,no)=>{server.once('error',no);server.listen(0,'127.0.0.1',ok)})
  return 'http://127.0.0.1:'+server.address().port
}
async function launch(url, entry) {
  child=spawn(browser,['--headless=new','--disable-gpu','--disable-background-networking','--disable-extensions','--disable-sync','--no-first-run','--no-default-browser-check','--no-proxy-server','--remote-debugging-port=0','--user-data-dir='+profile,url+entry],{windowsHide:true,stdio:'ignore'})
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
}

async function checkLAN(url){
  await until(()=>evaluate("isSecureContext && document.readyState==='complete' && document.querySelector('.auth-panel button[type=submit]')?.disabled===false"))
  assert.equal(await evaluate('location.origin'),url)
  assert.ok(await evaluate("!document.querySelector('.device-list,.viewer-panel') && !!window.RTCPeerConnection"))
  await until(()=>evaluate("navigator.serviceWorker.controller?.state === 'activated'"))
  const checks = await evaluate(`(async()=>{
    const get=path=>fetch(path,{method:'GET',credentials:'omit',cache:'no-store',redirect:'error',signal:AbortSignal.timeout(3000)})
    const status=await (await get('/api/v1/status')).json()
    const devices=await get('/api/v1/devices')
    return [status.service,status.stage,status.remoteAccess,devices.status]
  })()`)
  assert.deepEqual(checks,['remotedesk','desktop',true,401])
  const digest=bytes=>createHash('sha256').update(bytes).digest('hex')
  const html=await readFile(join(dist,'index.html'),'utf8')
  const paths=['/index.html','/theme.js','/sw.js',...Array.from(html.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g),m=>m[1])]
  assert.ok(paths.length>=5)
  for(const path of paths) {
    const remote=await evaluate(`(async()=>{
      const response=await fetch(${JSON.stringify(path)},{cache:'no-store',credentials:'omit',redirect:'error',signal:AbortSignal.timeout(3000)})
      if(!response.ok)return null
      const hash=await crypto.subtle.digest('SHA-256',await response.arrayBuffer())
      return Array.from(new Uint8Array(hash),b=>b.toString(16).padStart(2,'0')).join('')
    })()`)
    assert.equal(remote,digest(await readFile(join(dist,path))),'Local release mismatch '+path)
  }
  for (const width of [1280,390,320]) {
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    await checkButtonLayout(evaluate)
  }
  console.log('LAN_BROWSER_PASS: trusted HTTPS, matching release assets, worker, WebRTC, desktop API and anonymous denial')
}

const menu=async()=>{
  await evaluate("document.querySelector('.viewer-menu-trigger').click()")
  await until(()=>evaluate("!!document.querySelector('.viewer-dialog:modal')"))
}
const escape=async()=>{
  for(const type of ['keyDown','keyUp']) await cdp('Input.dispatchKeyEvent',{type,key:'Escape',code:'Escape',windowsVirtualKeyCode:27})
  await until(()=>evaluate("!document.querySelector('.viewer-dialog')"))
  assert.equal(await evaluate("document.activeElement === document.querySelector('.viewer-menu-trigger')"),true)
}
const singleMenu=async()=>{
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.viewer-session button')].filter(e=>e.getClientRects().length).map(e=>e.textContent.trim())"),['Меню'])
}

async function checkExchange() {
  exchange=await openExchange({dir,until,cdp,evaluate,menu,escape,singleMenu})
  desktopEnded=false
  await exchange.run()
  await until(()=>desktopEnded)
  await exchange.stop()
  exchange=undefined
}

async function checkFixture(url) {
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
  const workspaceHidden="!document.querySelector('.navigation,.viewer-panel,.data-tool') && document.querySelector('.app-header').getClientRects().length===0"
  assert.equal(await evaluate(workspaceHidden),true,'Protected workspace must not render while restoring a session')
  assert.equal(await evaluate("document.querySelector('.auth-panel button[type=submit]').disabled"),true)
  releaseBootCheck()
  await until(()=>evaluate("document.querySelector('.auth-panel button[type=submit]')?.disabled===false"))
  const appWorker="navigator.serviceWorker.controller?.state === 'activated' && navigator.serviceWorker.controller.scriptURL === location.origin + '/sw.js'"
  await until(()=>evaluate(appWorker))
  assert.deepEqual(await cacheSnapshot(),baseline,'RemoteDesk must not create or change cache entries on startup')
  await checkThemes({evaluate,cdp,until})
  for(const width of layoutWidths){
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    const controlHeight=width > 760 ? 36 : 44
    const login=await evaluate(`(() => {
      const card=document.querySelector('.auth-panel').getBoundingClientRect();
      const fields=[...document.querySelectorAll('.auth-panel input,.auth-panel button')].map(e=>e.getBoundingClientRect().height);
      const rows=[...document.querySelectorAll('.auth-actions button')].map(e=>e.getBoundingClientRect().top);
      return {width:card.width,height:card.height,centered:Math.abs(card.left-(document.documentElement.clientWidth-card.right))<0.5,fields,sideBySide:rows[0]===rows[1]};
    })()`)
    assert.ok(login.centered && login.width <= 408 && login.height <= (width > 760 ? 295 : 340),'Compact auth card at '+width+': '+JSON.stringify(login))
    await checkButtonLayout(evaluate)
    assert.equal(login.fields.length,4)
    assert.ok(login.fields.every(h=>h===controlHeight),'Mismatched login heights at '+width+': '+login.fields)
    assert.equal(login.sideBySide,true,'Use a single row when both auth labels fit at '+width)
    await evaluate("document.querySelector('.auth-actions button[type=button]').click()")
    await checkButtonLayout(evaluate)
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
  assert.equal(await evaluate("document.activeElement?.tagName !== 'MAIN'"),true,'Restoring the workspace must not focus the page')
  await evaluate("document.querySelector('.skip-link').focus()")
  await cdp('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',windowsVirtualKeyCode:13})
  await cdp('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13})
  assert.equal(await evaluate("document.activeElement?.tagName === 'MAIN' && getComputedStyle(document.activeElement).outlineStyle === 'none'"),true,'Skip link should focus main without an outline around the page')
  await cdp('Input.dispatchKeyEvent',{type:'keyDown',key:'Tab',code:'Tab',windowsVirtualKeyCode:9})
  await cdp('Input.dispatchKeyEvent',{type:'keyUp',key:'Tab',code:'Tab',windowsVirtualKeyCode:9})
  assert.equal(await evaluate("document.activeElement?.tagName === 'SELECT' && getComputedStyle(document.activeElement).outlineStyle === 'solid'"),true,'Keyboard controls still need a visible focus ring')
  console.log('AUTH_GATE_PASS: checking session, protected links, failed login, and authenticated destination')

  for(const width of layoutWidths){
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    const controlHeight=width > 760 ? 36 : 44
    assert.ok(await evaluate(`[...document.querySelectorAll('.navigation a,.header-tools button')].every(e=>e.getBoundingClientRect().height===${controlHeight})`),'Mismatched navigation heights at '+width)
    await evaluate("location.hash='#viewer'")
    await until(()=>evaluate("document.querySelector('h1')?.textContent==='Просмотр'"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Viewer overflow at '+width)
    assert.equal(await evaluate("!document.querySelector('.viewer-surface,.viewer-panel video')"),true,'Ready viewer should not render an idle player')
    assert.equal(await evaluate("[...document.querySelectorAll('.viewer-fields select')].every(e=>getComputedStyle(e).appearance==='none' && e.nextElementSibling?.querySelector('svg'))"),true,'Select arrows must use the Solar SVG')
    assert.equal(await evaluate("document.querySelectorAll('.viewer-panel button').length===2 && !!document.querySelector('.viewer-actions .primary') && !!document.querySelector('.viewer-menu-trigger')"),true,'Idle viewer should offer connection and its menu')
    await checkButtonLayout(evaluate)
    await evaluate("location.hash='#diagnostics'")
    await until(()=>evaluate("document.querySelector('h1')?.textContent==='Диагностика'"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Diagnostics overflow at '+width)
    assert.ok(await evaluate("[...document.querySelectorAll('.content details')].every(e=>!e.open)"),'Diagnostic tools should be collapsed by default')
    assert.equal(await evaluate("document.querySelectorAll('.content > details.workspace-row').length===4 && !document.querySelector('.content details details')"),true,'Diagnostics should expose four sibling rows')
    assert.equal(await evaluate("[...document.querySelectorAll('.content details > summary')].every(e=>getComputedStyle(e).listStyleType==='none' && e.querySelector('.disclosure-chevron svg'))"),true,'Disclosure arrows must use the Solar SVG')
    await evaluate("document.querySelector('.content details > summary').click()")
    assert.equal(await evaluate("getComputedStyle(document.querySelector('.content details .disclosure-chevron')).rotate"),'180deg')
    await evaluate("document.querySelectorAll('.content > details.workspace-row').forEach(e=>e.open=true)")
    assert.ok(await evaluate(`[...document.querySelectorAll('.content button,.content select,.data-tool input')].every(e=>e.getBoundingClientRect().height===${controlHeight})`),'Mismatched diagnostic control heights at '+width)
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Expanded diagnostics overflow at '+width)
    await checkButtonLayout(evaluate)
    await evaluate("location.hash='#devices'")
    await until(()=>evaluate("!!document.querySelector('#devices-title')"))
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Devices overflow at '+width)
    await checkButtonLayout(evaluate)
    assert.equal(await evaluate("document.querySelector('h1').classList.contains('sr-only')"),true)
    assert.equal(await evaluate("document.querySelectorAll('button[aria-label=\"Обновить\"]').length===1 && !!document.querySelector('.app-header button[aria-label=\"Обновить\"]')"),true)
  }
  console.log('PWA_LAYOUT_PASS: compact login and viewer, 36/44 px controls, 280–1280 CSS px including layout breakpoints')
  await checkSettings({evaluate,cdp})
  // The same synthetic session is restored across reload; no real account, grant or media.
  await cdp('Page.navigate',{url:url+'/#devices'})
  await cdp('Page.reload',{ignoreCache:false})
  await until(()=>evaluate("!!document.querySelector('button[aria-label=\"Открыть рабочий стол\"]')"))
  assert.equal(await evaluate("document.documentElement.dataset.palette"),'dark','Stored choice must survive navigation')
  assert.equal(await evaluate("document.activeElement?.tagName !== 'MAIN' && getComputedStyle(document.querySelector('main')).outlineStyle==='none'"),true,'Reload must not show a page-level focus ring')
  await checkSettings({evaluate,cdp,afterReload:true})
  await evaluate("document.querySelector('button[aria-label=\"Открыть рабочий стол\"]').click()")
  await until(()=>evaluate("document.querySelector('.viewer-device select')?.value==='synthetic-active'"))
  assert.equal(await evaluate("Array.from(document.querySelectorAll('.viewer-device option')).some(o=>o.value==='synthetic-revoked')"),false)
  await evaluate("(() => {const e=document.querySelector('.viewer-fields select'); e.value='';e.dispatchEvent(new Event('change',{bubbles:true}));})()")
  await until(()=>evaluate("document.querySelector('.viewer-actions .primary').disabled"))
  await evaluate("(() => {const e=document.querySelector('.viewer-fields select'); e.value='synthetic-active';e.dispatchEvent(new Event('change',{bubbles:true}));})()")
  await until(()=>evaluate("!document.querySelector('.viewer-actions .primary').disabled"))
  assert.equal(await evaluate("!document.querySelector('.viewer-surface,.viewer-panel video')"),true)
  assert.equal(await evaluate("document.querySelector('h1').textContent"),'Просмотр')
  assert.equal(await evaluate("!!document.querySelector('.viewer-dialog')"),false)
  await menu()
  assert.equal(await evaluate("document.activeElement.getAttribute('aria-label')"),'Закрыть панель')
  assert.ok(await evaluate("[...document.querySelectorAll('.viewer-fields select,.viewer-actions button,.viewer-dialog .check-option')].every(e=>e.getBoundingClientRect().height===44)"),'Mismatched viewer action heights')
  await checkButtonLayout(evaluate)
  assert.equal(await evaluate("document.querySelector('.viewer-dialog input[type=checkbox]').checked"),false)
  await escape()
  assert.equal(mutations,0,'Viewer navigation must not create grants')
  await evaluate("document.querySelector('.viewer-device .primary').click()")
  await until(()=>desktopUpdates>0)
  assert.equal(desktopRequest.deviceId,'synthetic-active')
  assert.equal(desktopRequest.scope,'view')
  assert.match(desktopRequest.offer,/m=video /)
  assert.doesNotMatch(desktopRequest.offer,/m=application /)
  await until(()=>evaluate("document.querySelector('.viewer-panel [role=status]')?.textContent.includes('Ожидается подтверждение')"))
  assert.equal(await evaluate(`(() => {
    const r=document.querySelector('.viewer-panel').getBoundingClientRect()
    return r.left===0 && r.top===0 && r.width===innerWidth && r.height===innerHeight &&
      document.querySelector('.navigation').getClientRects().length===0
  })()`),true,'Session must take over the viewport even when fullscreen is unavailable')
  await singleMenu()
  await menu()
  await evaluate("document.querySelector('button[aria-label=\"Завершить сеанс\"]').click()")
  await until(()=>desktopEnded)
  assert.equal(await evaluate("!!document.querySelector('.viewer-panel video')"),false)
  console.log('VIEWER_DEVICE_PASS: no mutations on navigation; explicit view-only request, pending consent and cancellation against synthetic API')

  // A fake peer supplies known stats only for this UI check, after the real browser offer test.
  desktopPhase='active'; desktopEnded=false
  await until(()=>evaluate("document.querySelector('.viewer-device .primary')?.disabled === false"))
  await evaluate(`(() => { window.originalPeer=window.RTCPeerConnection; window.RTCPeerConnection = class {
    constructor() { this.connectionState='new'; this.remoteDescription=null }
    addTransceiver() { return {setCodecPreferences(){}} }
    createDataChannel(label) {
      if(label!=='desktop-input-v1')throw Error('Unexpected channel')
      const sent=window.fixtureInput=[]
      const channel={readyState:'open',bufferedAmount:0,send(data){sent.push(JSON.parse(data))},close(){this.readyState='closed'}}
      queueMicrotask(()=>{channel.onopen();channel.onmessage({data:'{"keyboard":2}'})})
      return channel
    }
    createOffer() { return Promise.resolve({type:'offer',sdp:'synthetic-offer'}) }
    setConfiguration() {}
    setLocalDescription() { return Promise.resolve() }
    setRemoteDescription(answer) {
      this.remoteDescription=answer; this.connectionState='connected'; this.onconnectionstatechange?.();
      const screen=document.createElement('canvas'); screen.width=640; screen.height=360;
      const ctx=screen.getContext('2d'); let tick=0;
      this.picture=screen.captureStream(20); this.ontrack?.({track:this.picture.getVideoTracks()[0]});
      this.paint=setInterval(()=>{ctx.fillStyle=tick++%2?'#ce341a':'#168aa9';ctx.fillRect(0,0,640,360)},50);
      return Promise.resolve()
    }
    close() { this.connectionState='closed'; clearInterval(this.paint); this.picture?.getTracks().forEach(t=>t.stop()) }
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
  await until(()=>evaluate("!!document.querySelector('.remote-pointer')"))
  await singleMenu()
  await menu()
  assert.equal(await evaluate("!!document.querySelector('[data-page=keyboard],[data-page=pointer],.keyboard-text')"),false,'View only cannot show input controls')
  await escape()
  await cdp('Emulation.setTouchEmulationEnabled',{enabled:true,maxTouchPoints:2})
  await cdp('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x:120,y:380,id:1},{x:200,y:420,id:2}]})
  await cdp('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{x:40,y:320,id:1},{x:280,y:480,id:2}]})
  await cdp('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]})
  assert.ok(await evaluate("document.querySelector('.remote-screen video').getBoundingClientRect().width > innerWidth * 2"),'Pinch must scale the video instead of the page')
  await cdp('Emulation.setTouchEmulationEnabled',{enabled:false})
  await menu()
  await evaluate(`(() => {
    const original=URL.createObjectURL, click=HTMLAnchorElement.prototype.click
    URL.createObjectURL=function(blob) { window.fixtureSnapshot={type:blob.type,size:blob.size}; return original.call(URL,blob) }
    HTMLAnchorElement.prototype.click=function() { if(this.download==='remotedesk.png') window.fixtureSnapshot.download=this.download; else click.call(this) }
    document.querySelector('button[aria-label="Сохранить снимок рабочего стола"]').click()
  })()`)
  await until(()=>evaluate("window.fixtureSnapshot?.type==='image/png' && window.fixtureSnapshot.size>100 && window.fixtureSnapshot.download==='remotedesk.png'"))
  await evaluate("document.querySelector('[data-page=stats]').click()")
  await until(()=>evaluate("document.querySelector('.viewer-stats dl')?.textContent.includes('24 мс')"))
  assert.equal(await evaluate("!!document.querySelector('.viewer-dialog:modal .viewer-stats')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('МаршрутTURN')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('Браузер до TURNTLS')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('1280 × 720')"),true)
  assert.equal(await evaluate("document.querySelector('.viewer-stats dl').textContent.includes('192.0.2.10')"),false)
  assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'),true,'Statistics overflow at 320 CSS pixels')
  desktopPhase='revoked'
  await until(()=>desktopEnded)
  await until(()=>evaluate("!document.querySelector('.viewer-stats')"))
  console.log('VIEWER_STATS_PASS: 320 CSS px, synthetic selected ICE route/RTT/size, clears on simulated revocation')

  desktopPhase='active'; desktopEnded=false
  await checkControls({evaluate,cdp,until,menu,escape,singleMenu})
  assert.equal(desktopRequest.scope,'control')
  await until(()=>desktopEnded)
  if(withExchange) await checkExchange()
  await evaluate(`location.hash=${JSON.stringify('#devices?local='+localProof)}`)
  await until(()=>evaluate("!!document.querySelector('#devices-title')"))
  await until(()=>evaluate("document.querySelector('.local-device')?.textContent.includes('Этот компьютер')"))
  assert.equal(await evaluate("location.hash==='#devices' && !document.querySelector('.local-device button[aria-label=\"Открыть рабочий стол\"]')"),true)
  assert.equal(await evaluate("document.querySelector('.history').open"),false)
  await evaluate("document.querySelector('.history').open=true; document.querySelector('.history button').click()")
  await until(()=>evaluate("!document.querySelector('.history')"))
  await evaluate("window.confirm=()=>true; document.querySelector('.retired-devices').open=true; document.querySelector('.retired-devices button').click()")
  await until(()=>evaluate("!document.querySelector('.retired-devices')"))
  await evaluate("location.hash='#viewer'")
  await until(()=>evaluate("document.querySelector('.local-device-note')?.textContent.includes('This PC')"))
  assert.equal(await evaluate("!document.querySelector('.viewer-device option[value=synthetic-local]')"),true)
  const profileButton = "document.querySelector('button[aria-label=\"Открыть профиль\"]')"
  await evaluate(profileButton + '.focus(); ' + profileButton + '.click()')
  assert.equal(await evaluate("document.querySelector('.profile-dialog:modal .account-label')?.textContent"),account.email)
  assert.equal(await evaluate("document.activeElement?.getAttribute('aria-label')"),'Закрыть профиль')
  await cdp('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27})
  await cdp('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27})
  await until(()=>evaluate("!document.querySelector('.profile-dialog:modal')"))
  assert.equal(await evaluate('document.activeElement === ' + profileButton),true)
  await evaluate(profileButton + '.click()')
  await evaluate("Array.from(document.querySelectorAll('.profile-dialog button')).find(b=>b.textContent.trim()==='Выйти').click()")
  await until(()=>evaluate("!!document.querySelector('.auth-panel form')"))
  assert.equal(logoutCount,1)
  assert.equal(await evaluate(workspaceHidden),true,'Logout must remove the private workspace')
  await evaluate("location.hash='#diagnostics'")
  await cdp('Page.enable')
  const storageOverride=await cdp('Page.addScriptToEvaluateOnNewDocument',{source:`
    Object.defineProperty(window,'localStorage',{configurable:true,get(){throw new DOMException('denied','SecurityError')}})
    document.addEventListener('DOMContentLoaded',()=>{window.fixtureInitialPalette=document.documentElement.dataset.palette})
  `})
  await cdp('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'dark'},{name:'display-mode',value:'standalone'}]})
  await cdp('Page.reload',{ignoreCache:false})
  await until(()=>evaluate("document.readyState==='complete' && document.querySelector('.auth-panel button[type=submit]')?.disabled===false && window.fixtureInitialPalette"))
  assert.equal(await evaluate("document.querySelector('.auth-actions button[type=button]')===null"),true,'Closed registration must hide the sign-up action')
  assert.deepEqual(await evaluate("[window.fixtureInitialPalette,document.documentElement.dataset.theme,matchMedia('(prefers-color-scheme: dark)').matches]"),['dark','system',true])
  await checkThemes({evaluate,cdp,until})
  await evaluate("window.dispatchEvent(new CustomEvent('remotedesk-appearance',{detail:{accent:'#abcdef',density:'roomy'}}))")
  assert.deepEqual(await evaluate("[document.documentElement.dataset.storage,document.documentElement.dataset.density,document.documentElement.dataset.accent]"),['temporary','roomy','#abcdef'])
  await cdp('Page.removeScriptToEvaluateOnNewDocument',{identifier:storageOverride.identifier})
  console.log('THEME_STORAGE_PASS: standalone display emulation, storage denial, system change and explicit override')
  assert.equal(await evaluate(workspaceHidden),true)
  await until(()=>evaluate(appWorker))

  server.closeAllConnections()
  await new Promise(resolve=>server.close(resolve))
  server=undefined
  await cdp('Page.navigate',{url:url+'/'})
  await until(()=>evaluate("document.querySelector('h1')?.textContent==='Нет подключения'"))
  assert.equal(await evaluate("!!document.querySelector('form,script')"),false)
  for(const value of ['light','dark']){
    await cdp('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value}]})
    await until(async()=>await evaluate('getComputedStyle(document.documentElement).colorScheme')===value)
  }
  assert.deepEqual(await cacheSnapshot(),baseline,'RemoteDesk must not create or change cache entries, including offline')
  console.log('PWA_BROWSER_PASS: 280–1280 CSS px, anonymous routes, unchanged Cache Storage, offline fallback')
}

try {
  const lan=process.argv.includes('--lan')
  if(lan && withExchange)throw Error('LAN checks are anonymous and read-only')
  const url=lan?localHTTPS():await startFixture()
  if(exchangeOnly) {
    // Start the local fixture with its synthetic viewer already signed in.
    authenticated=true
    releaseBootCheck()
    await launch(url,'/#devices')
    await until(()=>evaluate("!!document.querySelector('button[aria-label=\"Открыть рабочий стол\"]')"))
    await evaluate("window.originalPeer=window.RTCPeerConnection; document.querySelector('button[aria-label=\"Открыть рабочий стол\"]').click()")
    await until(()=>evaluate("document.querySelector('.viewer-device select')?.value==='synthetic-active'"))
    await checkExchange()
  } else if(lan) {
    await launch(url,'/#devices')
    await checkLAN(url)
  } else {
    await launch(url,baselinePath)
    await checkFixture(url)
  }
}finally{
  releaseBootCheck()
  exchange?.abort()
  socket?.close()
  if(child?.pid)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true,stdio:'ignore',timeout:5000})
  if(server){server.closeAllConnections();await new Promise(r=>server.close(r))}
  stopBrowserProfile(profile)
  await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
