import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { extname, join, resolve } from 'node:path'
import { tmpdir } from 'node:os'
import { localHTTPS } from './local-origin.mjs'

if(process.platform!=='win32')throw new Error('Windows WebView2 fixture')
const lan=process.argv.includes('--lan')
const build=process.argv.includes('--packaged')?'x86_64-pc-windows-msvc/release':process.argv.includes('--release')?'release':'debug'
const exe=resolve('target',build,'remotedesk-native.exe')
const dist=resolve(process.env.REMOTEDESK_WEB_DIST ?? 'apps/web/dist')
assert.ok(existsSync(exe),'Build native viewer first')
if(!lan)assert.ok(existsSync(join(dist,'index.html')),'Build web first')
const denied=spawnSync(exe,['unexpected-argument'],{windowsHide:true,timeout:5000,stdio:'ignore'})
assert.equal(denied.status,1,'Unknown arguments must be denied')
const dir=await mkdtemp(join(tmpdir(),'remotedesk-native-test-'))
const profile=join(dir,'profile')
const mime={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.json':'application/json','.webmanifest':'application/manifest+json','.png':'image/png'}
let server,child,origin
const seen=new Set()
let launchError
let ready=false
let mutations=0
try {
  if(lan) {
    origin=localHTTPS()
    child=spawn(exe,[],{windowsHide:true,stdio:'ignore',env:{
      ...process.env,REMOTEDESK_ORIGIN:origin,WEBVIEW2_USER_DATA_FOLDER:profile
    }})
    child.once('error',e=>{launchError=e})
    const deadline=Date.now()+18000
    for(;;){
      await new Promise(resolve=>setTimeout(resolve,300))
      if(launchError)throw launchError
      if(child.exitCode!==null)throw new Error('Viewer exited before opening trusted LAN origin')
      const title=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',
        '$w=Get-Process -Id '+child.pid+' -ErrorAction Stop; if(!$w.MainWindowHandle -or !$w.MainWindowTitle.EndsWith($env:REMOTEDESK_HTTPS_ORIGIN)){exit 1}'
      ],{windowsHide:true,stdio:'ignore',timeout:3000})
      if(title.status===0)break
      if(Date.now()>deadline)throw new Error('Native LAN window did not open')
    }
    console.log('NATIVE_LAN_PASS: HTTPS API preflight and window title, no login')
  } else await checkFixture()
} finally {
  if(child?.pid && child.exitCode===null){
    const killed=spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true,stdio:'ignore',timeout:5000})
    if(killed.error)throw new Error('Native fixture cleanup failed')
  }
  if(server?.listening){
    server.closeAllConnections()
    await new Promise(r=>server.close(r))
  }
  // The WebView2 runtime can keep a child process after its parent exits.
  // Match only the exact temporary profile, not all WebView2 processes.
  const cleanup=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',"$p=$env:REMOTEDESK_OWNED_PROFILE; if(!$p){exit 1}; Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($p) } | ForEach-Object { Stop-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }"],{env:{...process.env,REMOTEDESK_OWNED_PROFILE:profile},windowsHide:true,stdio:'ignore',timeout:10000})
  if(cleanup.error||cleanup.status!==0)throw new Error('Owned WebView2 cleanup failed')
  await rm(dir,{recursive:true,force:true,maxRetries:8,retryDelay:250})
}

async function checkFixture() {
  server=createServer(async(req,res)=>{
    try{
      const url=new URL(req.url,origin)
      const path=url.pathname
      res.setHeader('Cache-Control','no-store')
      if(req.method!=='GET'){mutations++;res.writeHead(405).end();return}
      if(path==='/fixture/theme'){
        seen.add('theme')
        if(url.searchParams.get('picker')==='true')seen.add('picker')
        res.writeHead(204).end();return
      }
      if(path==='/api/v1/status'){
        seen.add('status')
        res.setHeader('Content-Type','application/json')
        res.end(JSON.stringify({service:'remotedesk',status:'ok',stage:ready ? 'desktop' : 'identity',remoteAccess:true}))
        return
      }
      if(path==='/api/v1/auth/me'){
        seen.add('identity')
        res.writeHead(401,{'Content-Type':'application/json'}).end('{"error":"unauthenticated"}')
        return
      }
      if(path.startsWith('/api/')){res.writeHead(404).end();return}
      if(path==='/' && url.search==='?client=native')seen.add('entry')
      if(path==='/sw.js')seen.add('serviceworker')
      if(!['/','/theme.js','/manifest.webmanifest','/sw.js'].includes(path)&&!/^\/(assets|icons)\/[A-Za-z0-9._-]+$/.test(path)){res.writeHead(404).end();return}
      const file=join(dist,path==='/'?'index.html':path.slice(1))
      const bytes=await readFile(file)
      res.setHeader('Content-Type',mime[extname(file)]??'application/octet-stream')
      if(path==='/theme.js'){
        // Observe the real WebView2 document before Vue, then drive the same
        // preference control as the browser. No Tauri bridge or test accounts.
        res.end(bytes.toString('utf8')+`
;(() => {
  const root=document.documentElement
  const reloaded=sessionStorage.getItem('fixture')==='reload'
  if(reloaded && (root.dataset.theme!=='dark'||root.dataset.palette!=='dark'||
    root.dataset.accent!=='#010102'||root.dataset.density!=='compact'||Number(root.dataset.inkContrast)<4.5||
    Number(root.dataset.buttonContrast)<4.5||root.dataset.ink===root.dataset.accent))return
  const wait=setInterval(async()=>{
    const field=document.querySelector('.auth-main .theme-setting select')
    if(!field)return
    clearInterval(wait)
    if(reloaded) {
      if(field.value==='dark'&&getComputedStyle(root).colorScheme==='dark'){
        await fetch('/fixture/theme?picker='+(typeof window.showSaveFilePicker==='function'))
      }
      return
    }
    const change=async choice=>{
      field.value=choice
      field.dispatchEvent(new Event('change',{bubbles:true}))
      await new Promise(resolve=>setTimeout(resolve,60))
      const palette=choice==='system'?(matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light'):choice
      if(root.dataset.theme!==choice||root.dataset.palette!==palette||getComputedStyle(root).colorScheme!==palette)throw Error('theme')
      return getComputedStyle(root).backgroundColor
    }
    const light=await change('light')
    await change('system')
    const dark=await change('dark')
    if(light===dark || document.documentElement.scrollWidth>innerWidth) return
    window.dispatchEvent(new CustomEvent('remotedesk-appearance',{detail:{density:'compact',accent:'#010102'}}))
    sessionStorage.setItem('fixture','reload')
    location.reload()
  },60)
})()`)
        return
      }
      res.end(bytes)
    }catch{res.writeHead(404).end()}
  })
  server.requestTimeout=5000
  // Never reuse an existing server or send credentials to it.
  await new Promise((ok,no)=>{server.once('error',no);server.listen(0,'127.0.0.1',ok)})
  origin='http://127.0.0.1:'+server.address().port
  const env={...process.env,REMOTEDESK_ORIGIN:origin,WEBVIEW2_USER_DATA_FOLDER:profile}
  // Async spawn keeps the synthetic HTTP server responsive during preflight.
  const refused=spawn(exe,[],{windowsHide:true,stdio:'ignore',env})
  const refusedCode=await new Promise((ok,no)=>{
    const timer=setTimeout(()=>{refused.kill();no(new Error('preflight did not deny incompatible API'))},6000)
    refused.once('error',e=>{clearTimeout(timer);no(e)})
    refused.once('exit',code=>{clearTimeout(timer);ok(code)})
  })
  assert.equal(refusedCode,1,'incompatible API must be denied before window startup')
  assert.ok(!seen.has('entry'),'preflight must deny before loading UI')
  seen.clear();ready=true
  child=spawn(exe,[],{windowsHide:true,stdio:'ignore',env})
  child.once('error',e=>{launchError=e})
  const deadline=Date.now()+25000
  while(!['entry','status','identity','theme'].every(x=>seen.has(x))){
    if(launchError)throw launchError
    if(child.exitCode!==null)throw new Error('Native viewer exited before its UI loaded')
    if(Date.now()>deadline)throw new Error('Native viewer missing UI checks, observed '+[...seen].join(', '))
    await new Promise(r=>setTimeout(r,150))
  }
  await new Promise(r=>setTimeout(r,500))
  assert.equal(child.exitCode,null)
  assert.equal(mutations,0)
  console.log('NATIVE_PREFLIGHT_PASS: incompatible API denied before viewer startup')
  assert.ok(!seen.has('serviceworker'),'Native shell must not register the PWA worker')
  console.log('NATIVE_WEBVIEW2_PASS: pinned origin, Vue startup, same-origin status/identity, theme, density, accent contrast and reload, no service worker, file picker='+seen.has('picker'))
}
