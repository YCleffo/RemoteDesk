// One real Chromium ↔ Windows Rust peer, with synthetic signaling/video and
// an isolated file root. No accounts, system input, clipboard or screen access.
import { checkClipboard, checkFolders } from './exchange-panels.mjs'
import assert from 'node:assert/strict'
import { checkButtonLayout } from './viewer-controls.mjs'
import { spawn, spawnSync } from 'node:child_process'
import { join, resolve } from 'node:path'
import { createHash, randomBytes } from 'node:crypto'
import { existsSync } from 'node:fs'
import { mkdir, readFile, readdir, writeFile, rename } from 'node:fs/promises'

const sha = value => createHash('sha256').update(value).digest('hex')
export function buildContract(dir) {
  const localGo=resolve('.tools/go/bin/go.exe')
  const go=existsSync(localGo)?localGo:'go.exe'
  const result=spawnSync(go,['test','-mod=readonly','-tags','browserfixture','-c','-o',join(dir,'contract.test.exe'),'./internal/identity'],{
    cwd:resolve('apps/server'),timeout:120000,windowsHide:true,encoding:'utf8',
  })
  assert.equal(result.status,0,'Could not compile Go contract test: '+(result.error?.message??result.stderr))
}

export function verifyContract(dir,sample) {
  const result=spawnSync(join(dir,'contract.test.exe'),['-test.run=^TestBrowserContract$','-test.timeout=3s'],{
    windowsHide:true,timeout:5000,encoding:'utf8',input:JSON.stringify(sample),
  })
  assert.equal(result.status,0,'Go signaling contract rejected generated media: '+result.stdout)
}

export async function openExchange({dir,until,cdp,evaluate,menu,escape,singleMenu}) {
  const root=join(dir,'RemoteDesk Share'), destination=join(dir,'downloads'), selection=join(dir,'picker')
  await Promise.all([mkdir(root),mkdir(destination),mkdir(selection)])
  const sample=randomBytes(6*1024*1024+137)
  const name='данные.bin'
  await writeFile(join(selection,name),sample)
  await writeFile(join(selection,'cancel.bin'),sample)
  await writeFile(join(selection,'revoke.bin'),sample)
  await writeFile(join(root,'exists.txt'),'original')
  await writeFile(join(selection,'exists.txt'),'replaced')
  const cargo=spawn('cargo.exe',['test','-p','remotedesk-agent','--locked','browser_native_exchange','--','--ignored'],{
    windowsHide:true,stdio:'ignore',env:{...process.env,REMOTEDESK_BROWSER_PEER_DIR:dir,CARGO_BUILD_JOBS:'2'},
  })
  let candidates,contract=false,quality,options,muted,monitor=0,encoder,appliedOptions,version=0
  let launchError,request,sent=false,blockedUntil=0,revoked=false,paused=0
  cargo.on('error',error=>{launchError=error})
  function abort(){
    if (cargo.pid && cargo.exitCode===null && cargo.signalCode===null) {
      spawnSync('taskkill.exe',['/PID',String(cargo.pid),'/T','/F'],{windowsHide:true,stdio:'ignore',timeout:5000})
    }
  }
  try {
    await until(()=>{
      if(launchError) throw launchError
      if(cargo.exitCode!==null) throw Error('Rust exchange fixture failed to start')
      return existsSync(join(dir,'ready'))
    },120000)
  } catch(error){abort();throw error}
  const prepare=value=>{
    request=value
    assert.equal(value.scope,'control')
    assert.equal(value.directOnly,true)
    assert.equal(value.audio,true)
    assert.equal(value.monitors,2)
    assert.deepEqual(value.data,{list:true,read:true,write:true,folders:true,replace:true,clipboard:true})
  }
  async function snapshot(body,res){
    if(revoked){res.writeHead(404,{'Content-Type':'application/json'});res.end('{"error":"desktop_ended"}');return}
    if(Date.now()<blockedUntil){paused++;res.writeHead(503,{'Content-Type':'application/json'});res.end('{"error":"busy"}');return}
    const {quality:profile,fps,maxKbps,software}=body
    const video={quality:profile,fps,maxKbps,software}
    const next=JSON.stringify({...video,monitor:body.monitor})
    if(appliedOptions!==next) {
      appliedOptions=next
      await writeFile(join(dir,'options.tmp'),next,{flag:'wx'})
      await rename(join(dir,'options.tmp'),join(dir,'options-'+(++version)))
    }
    const report=join(dir,'published-'+version)
    if(existsSync(report)) {
      const actual=JSON.parse(await readFile(report,'utf8'))
      assert.equal(actual.monitor,body.monitor??0)
      monitor=actual.monitor
      encoder=actual.encoder
    }
    quality=body.quality
    options=[body.fps,body.maxKbps,body.software]
    muted=!!body.audioMuted
    if(!sent && body.candidates?.length) {
      candidates=body.candidates
      const first=body.candidates.filter(c=>c.sdpMLineIndex===0).map(c=>'a='+c.candidate+'\r\n').join('')
      const offer=request.offer.replace('m=audio ',first+'m=audio ')
      assert.ok(offer.length<=7000)
      await writeFile(join(dir,'offer.tmp'),offer,{flag:'wx'})
      await rename(join(dir,'offer.tmp'),join(dir,'offer.sdp'))
      sent=true
    }
    const answerPath=join(dir,'answer.sdp')
    const answer=existsSync(answerPath)?await readFile(answerPath,'utf8'):undefined
    if(answer&&!contract){
      const {scope,offer,data,audio,monitors,directOnly}=request
      verifyContract(dir,{scope,offer,answer,data,audio,monitors,candidates,directOnly,...video})
      contract=true
      console.log('GO_DESKTOP_CONTRACT_PASS: Chromium offer and candidates, Windows answer, exact consent and active lease')
    }
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({id:request.id,directOnly:request.directOnly,scope:request.scope,data:request.data,audio:request.audio,monitors:request.monitors,monitor,encoder,phase:answer?'active':'awaiting-approval',answer,leaseMs:6000}))
  }

  const click=selector=>evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`)
  const waitFor=async (expression,label,ms=10000)=>{
    try { await until(()=>evaluate(expression),ms) }
    catch {
      const status=await evaluate(`[...document.querySelectorAll('.viewer-panel [role=status],.viewer-panel [role=alert]')].map(e=>e.textContent.slice(0,120)).join(' | ')`)
      throw Error('Exchange '+label+' failed, native='+cargo.exitCode+' status='+status)
    }
  }
  const browse=async()=>{
    if(!await evaluate("document.querySelector('[data-files=browse]')?.getAttribute('aria-pressed')==='true'")) await click('[data-files=browse]')
    await waitFor("document.querySelector('.file-actions .primary')?.disabled===false",'browse files')
  }
  const pick=async (filename,folder=false)=>{
    await browse()
    const {root:doc}=await cdp('DOM.getDocument')
    const {nodeId}=await cdp('DOM.querySelector',{nodeId:doc.nodeId,selector:folder?'.file-actions input[webkitdirectory]':'.file-actions input[type=file]:not([webkitdirectory])'})
    await cdp('DOM.setFileInputFiles',{nodeId,files:[join(selection,filename)]})
  }
  const latest="document.querySelector('.transfer[data-latest=true]')"
  const verified=label=>waitFor(latest+"?.textContent.includes('SHA-256 совпадает')",label,40000)
  const transferStarted=()=>waitFor(`(() => {const p=${latest}?.querySelector('progress');return p?.value>0 && p.value<p.max})()`,'progress')
  const rtt=()=>evaluate(`(async()=>{
    const stats=await window.exchangePeer.getStats()
    const transport=Array.from(stats.values()).find(s=>s.type==='transport' && s.selectedCandidatePairId)
    const pair=stats.get(transport?.selectedCandidatePairId)
    return {ms:pair?.currentRoundTripTime*1000,local:stats.get(pair?.localCandidateId)?.candidateType,remote:stats.get(pair?.remoteCandidateId)?.candidateType}
  })()`)
  async function run(){
    await waitFor("document.querySelector('.viewer-device .primary')?.disabled === false",'ready')
    await cdp('Browser.setDownloadBehavior',{behavior:'allow',downloadPath:destination})
    await evaluate(`window.RTCPeerConnection=class extends window.originalPeer {
      constructor(...args){super(...args);window.exchangePeer=this}
    };true`)
    await menu()
    await evaluate(`(() => {
      const e=document.querySelector('.viewer-dialog select')
      e.value='control';e.dispatchEvent(new Event('change',{bubbles:true}))
    })()`)
    for(const right of ['list','read','write','folders','replace','clipboard']) await click('.data-rights [name='+right+']')
    await click('input[name=monitors]')
    await click('input[name=audio]')
    const change=(name,choice)=>evaluate(`(() => {
      const e=document.querySelector('.viewer-dialog select[name=${name}]')
      e.value=${JSON.stringify(choice)};e.dispatchEvent(new Event('change',{bubbles:true}))
    })()`)
    const profile=async choice=>{
      await click('[data-page=connection]')
      const live=await evaluate("!!document.querySelector('.viewer-session')")
      assert.equal(await evaluate("!!document.querySelector('.viewer-dialog select[name=route]')"),!live)
      if(!live) {
        await change('route','direct')
        await change('fps','15')
        await change('bitrate','1500')
        await click('input[name=software]')
        if(await evaluate("!!document.querySelector('.viewer-dialog select[name=buffer]')")) await change('buffer','30')
      }
      if(choice==='auto') await click('.reset-connection')
      else await change('quality',choice)
      await click('[aria-label="Назад в меню"]')
      assert.equal(await evaluate("document.activeElement.dataset.page"),'connection')
    }
    await profile('detail')
    await cdp('Emulation.setDeviceMetricsOverride',{width:320,height:650,deviceScaleFactor:1,mobile:false})
    await checkButtonLayout(evaluate)
    await cdp('Emulation.setDeviceMetricsOverride',{width:1280,height:800,deviceScaleFactor:1,mobile:false})
    // One autoplay rejection must leave video and file access usable.
    await evaluate(`(() => {
      const play=HTMLMediaElement.prototype.play
      HTMLMediaElement.prototype.play=function(...args) {
        if(this.tagName==='AUDIO'&&!window.rejectedAudio) {
          window.rejectedAudio=true
          return Promise.reject(new DOMException('gesture','NotAllowedError'))
        }
        return play.apply(this,args)
      }
    })()`)
    await escape()
    await click('.viewer-actions .primary')
    await waitFor("document.querySelector('.remote-pointer')?.tabIndex===0",'real H.264',20000)
    await singleMenu()
    await menu()
    await until(()=>muted===true && quality==='detail')
    assert.deepEqual(options,[15,1500,true])
    const resolution=(width,height)=>waitFor(`(() => {
      const v=document.querySelector('.remote-screen video')
      return v?.videoWidth===${width} && v?.videoHeight===${height}
    })()`,'decoded '+width+'x'+height)
    await resolution(1280,720)
    await until(()=>encoder==='software')
    assert.deepEqual(await evaluate("exchangePeer.getConfiguration().iceServers"),[])
    const buffer=()=>evaluate("exchangePeer.getReceivers().find(e=>e.track.kind==='video')?.jitterBufferTarget??null")
    if(await evaluate("'jitterBufferTarget' in RTCRtpReceiver.prototype")) assert.equal(await buffer(),30)
    await waitFor("document.querySelector('[data-audio]')?.textContent.includes('Включить')",'blocked autoplay')
    // Playback after an autoplay rejection needs an actual activation.
    const center=await evaluate(`(() => {
      const button=document.querySelector('[data-audio]')
      button.scrollIntoView({block:'center'})
      const r=button.getBoundingClientRect()
      return {x:r.x+r.width/2,y:r.y+r.height/2}
    })()`)
    for (const type of ['mousePressed','mouseReleased']) {
      await cdp('Input.dispatchMouseEvent',{type,...center,button:'left',clickCount:1})
    }
    await waitFor("document.querySelector('[data-audio]')?.textContent.includes('Выключить')",'audio activation')
    await profile('economy')
    await until(()=>muted===false && quality==='economy')
    await resolution(852,480)
    await waitFor(`(async()=>{
      const reports=Array.from((await exchangePeer.getStats()).values())
      const inbound=reports.find(r=>r.type==='inbound-rtp'&&r.kind==='audio')
      return inbound?.totalSamplesReceived>0 && reports.some(r=>r.id===inbound.codecId&&r.mimeType.toLowerCase()==='audio/opus')
    })()`,'Opus decoding')
    await click('[data-audio]')
    assert.equal(await evaluate("document.querySelector('.remote-screen audio').muted"),true)
    await profile('auto')
    await until(()=>muted===true && quality==='detail')
    assert.deepEqual(options,[undefined,undefined,undefined])
    await resolution(1280,720)
    if(await evaluate("'jitterBufferTarget' in RTCRtpReceiver.prototype")) assert.equal(await buffer(),60)
    console.log('LIVE_SETTINGS_PASS: direct only, 1280x720 to 852x480 to 1280x720, H.264 encoder controls, playout buffer and reset')
    console.log('AUDIO_OPUS_PASS: synthesized silence, browser decoding, gesture recovery, mute and quality negotiation')
    for(const next of [1,0]){
      await evaluate(`(() => {
        const select=document.querySelector('.viewer-dialog select[name=monitor]')
        select.value='${next}';select.dispatchEvent(new Event('change',{bubbles:true}))
      })()`)
      await waitFor("document.querySelector('.remote-pointer')?.tabIndex===-1 && document.body.innerText.includes('Переключаем монитор')",'monitor freeze')
      await waitFor("document.querySelector('.remote-pointer')?.tabIndex===0",'monitor ready')
      assert.equal(monitor,next)
      if(next)await resolution(960,540)
      else await resolution(1280,720)
      await menu()
    }
    await click('[data-page=stats]')
    assert.ok(['software','hardware'].includes(encoder))
    await waitFor(`document.querySelector('.viewer-stats')?.innerText.includes('${encoder==='hardware'?'Аппаратное':'Программное'}')`,'encoder status')
    await escape();await menu()
    console.log('MONITOR_SWITCH_PASS: two synthetic displays, decoded 720p to 540p to 720p, input gated during both switches')
    await click('[data-page=keyboard]')
    await waitFor("document.querySelectorAll('.keycap').length===104",'keyboard v2')
    for(const code of ['ControlLeft','KeyC','ControlRight','KeyV','ControlLeft','KeyZ','ShiftLeft','ArrowRight','AltLeft','Tab','MetaLeft','KeyE','F12','Numpad1','NumpadEnter','Enter']) {
      await click('[data-code='+code+']')
    }
    await evaluate(`(() => {
      const field=document.querySelector('.keyboard-text input')
      field.value='Привет Windows';field.dispatchEvent(new Event('input',{bubbles:true}))
    })()`)
    await evaluate("document.querySelector('.keyboard-text').requestSubmit()")
    await until(()=>existsSync(join(dir,'keys-ok')))
    await escape();await menu()
    await waitFor("document.querySelector('[data-page=files]')?.disabled===false",'open channel')
    await click('[data-page=files]')
    await waitFor("document.querySelector('.file-list')?.textContent.includes('exists.txt')",'file listing')
    await cdp('Emulation.setDeviceMetricsOverride',{width:320,height:650,deviceScaleFactor:1,mobile:false})
    assert.ok(await evaluate("document.querySelector('.viewer-dialog').scrollWidth<=document.querySelector('.viewer-dialog').clientWidth+1"))
    await checkButtonLayout(evaluate)
    const before=await rtt()
    for(const kind of [before.local,before.remote]) assert.ok(['host','srflx','prflx'].includes(kind))
    await pick(name)
    await transferStarted()
    const during=await rtt()
    assert.equal(await evaluate("document.querySelector('[data-files=transfers]').getAttribute('aria-pressed')"),'true')
    assert.equal(await evaluate(latest+".querySelector('button').getBoundingClientRect().bottom < innerHeight"),true,'Cancellation must be immediately visible at 320px')
    assert.ok(Number.isFinite(before.ms) && Number.isFinite(during.ms))
    blockedUntil=Date.now()+1500
    await waitFor("document.querySelector('.file-panel .notice')?.textContent.includes('прервана')",'suspension')
    await verified('upload and resume')
    assert.ok(paused>0)
    assert.equal(sha(await readFile(join(root,name))),sha(sample))
    await browse()
    await waitFor("document.querySelector('.file-list')?.textContent.includes('данные.bin')",'directory refresh')
    await click('[aria-label="Скачать данные.bin"]')
    await until(()=>existsSync(join(destination,name)),40000)
    assert.equal(sha(await readFile(join(destination,name))),sha(sample))
    await verified('download')
    await checkButtonLayout(evaluate)
    console.log('DATA_RTT_MS before='+before.ms+' during='+during.ms+' pair='+before.local+'/'+before.remote+' bytes='+sample.length)
    await pick('cancel.bin');await transferStarted()
    await evaluate(latest+".querySelector('button').click()")
    await waitFor(latest+"?.textContent.includes('Отменено')",'cancel')
    assert.ok(!existsSync(join(root,'cancel.bin')))
    const panels={click,waitFor,evaluate,root,destination,selection,pick,browse,verified,until,latest,menu,escape}
    await checkFolders(panels)
    await checkClipboard(panels)
    await pick('exists.txt')
    await waitFor(latest+"?.querySelector('.end-session')",'conflict')
    await checkButtonLayout(evaluate)
    assert.equal(await readFile(join(root,'exists.txt'),'utf8'),'original')
    await evaluate(latest+".querySelector('.end-session').click()")
    await verified('replacement')
    assert.equal(await evaluate("document.querySelector('.transfer').dataset.latest"),'true','Most recent completion on top')
    assert.equal(await evaluate("document.querySelector('.viewer-dialog').scrollWidth<=document.querySelector('.viewer-dialog').clientWidth+1"),true)
    await click('.file-queue > button')
    await waitFor("document.querySelector('[data-files=browse]')?.getAttribute('aria-pressed')==='true'",'clearing completed jobs')
    assert.equal(await readFile(join(root,'exists.txt'),'utf8'),'replaced')
    await pick('revoke.bin');await transferStarted()
    revoked=true
    await waitFor("!document.querySelector('.viewer-session')",'revocation')
    await writeFile(join(dir,'decoded'),'ok',{flag:'wx'})
  }
  async function stop() {
    await until(()=>cargo.exitCode!==null,10000)
    assert.equal(cargo.exitCode,0,'Rust fixture exit')
    assert.ok(contract,'Go signaling contract must pass')
    assert.ok(!existsSync(join(root,'revoke.bin')))
    assert.ok(!(await readdir(root)).some(n=>n.startsWith('.remotedesk-')))
    console.log('EXCHANGE_BROWSER_PASS: direct WebRTC, real disk, ordered keys, SHA-256 in both directions, recovery, cancel, replace and revoke')
  }
  return {prepare,snapshot,run,stop,abort}
}
