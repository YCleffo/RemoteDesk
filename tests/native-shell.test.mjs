import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { extname, join, resolve } from 'node:path'
import { tmpdir } from 'node:os'

if(process.platform!=='win32')throw new Error('Windows WebView2 fixture')
const exe=resolve('target/debug/remotedesk-native.exe')
const dist=resolve('apps/web/dist')
assert.ok(existsSync(exe),'Build debug native viewer first')
assert.ok(existsSync(join(dist,'index.html')),'Build web first')
const denied=spawnSync(exe,['unexpected-argument'],{windowsHide:true,timeout:5000,stdio:'ignore'})
assert.equal(denied.status,1,'Unknown arguments must be denied')
const dir=await mkdtemp(join(tmpdir(),'remotedesk-native-test-'))
const profile=join(dir,'profile')
const mime={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.json':'application/json','.webmanifest':'application/manifest+json','.png':'image/png'}
let server,child
const seen=new Set()
let launchError
let ready=false
let mutations=0
try {
  server=createServer(async(req,res)=>{
    try{
      const url=new URL(req.url,'http://127.0.0.1:5173')
      const path=url.pathname
      res.setHeader('Cache-Control','no-store')
      if(req.method!=='GET'){mutations++;res.writeHead(405).end();return}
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
      if(!['/','/manifest.webmanifest','/sw.js'].includes(path)&&!/^\/(assets|icons)\/[A-Za-z0-9._-]+$/.test(path)){res.writeHead(404).end();return}
      const file=join(dist,path==='/'?'index.html':path.slice(1))
      const bytes=await readFile(file)
      res.setHeader('Content-Type',mime[extname(file)]??'application/octet-stream')
      res.end(bytes)
    }catch{res.writeHead(404).end()}
  })
  server.requestTimeout=5000
  // Never reuse an existing server or send credentials to it.
  await new Promise((ok,no)=>{server.once('error',no);server.listen(5173,'127.0.0.1',ok)})
  // Async spawn keeps the synthetic HTTP server responsive during preflight.
  const refused=spawn(exe,[],{windowsHide:true,stdio:'ignore',env:{...process.env,WEBVIEW2_USER_DATA_FOLDER:profile}})
  const refusedCode=await new Promise((ok,no)=>{
    const timer=setTimeout(()=>{refused.kill();no(new Error('preflight did not deny incompatible API'))},6000)
    refused.once('error',e=>{clearTimeout(timer);no(e)})
    refused.once('exit',code=>{clearTimeout(timer);ok(code)})
  })
  assert.equal(refusedCode,1,'incompatible API must be denied before window startup')
  assert.ok(!seen.has('entry'),'preflight must deny before loading UI')
  seen.clear();ready=true
  child=spawn(exe,[],{windowsHide:false,stdio:'ignore',env:{...process.env,WEBVIEW2_USER_DATA_FOLDER:profile}})
  child.once('error',e=>{launchError=e})
  const deadline=Date.now()+25000
  while(!['entry','status','identity'].every(x=>seen.has(x))){
    if(launchError)throw launchError
    if(child.exitCode!==null)throw new Error('Native viewer exited before its UI loaded')
    if(Date.now()>deadline)throw new Error('Native viewer did not load the synthetic API')
    await new Promise(r=>setTimeout(r,150))
  }
  await new Promise(r=>setTimeout(r,500))
  assert.equal(child.exitCode,null)
  assert.equal(mutations,0)
  console.log('NATIVE_PREFLIGHT_PASS: incompatible API denied before viewer startup')
  assert.ok(!seen.has('serviceworker'),'Native shell must not register the PWA worker')
  console.log('NATIVE_WEBVIEW2_PASS: fixed entry, Vue startup, same-origin status/identity, no service worker')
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
