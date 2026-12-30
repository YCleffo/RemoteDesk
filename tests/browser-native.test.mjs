import { stopBrowserProfile } from './browser-profile.mjs'
import { buildContract, verifyContract } from './exchange-browser.mjs'
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { spawn, spawnSync } from 'node:child_process'
import { mkdtemp, writeFile, readFile, rename, rm } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

if (process.platform !== 'win32') throw new Error('Windows is required')
const webview = process.argv.includes('--webview')
const build = process.argv.includes('--packaged') ? 'x86_64-pc-windows-msvc/release' : process.argv.includes('--release') ? 'release' : 'debug'
const browser = webview ? resolve('target',build,'remotedesk-native.exe') : process.env.REMOTEDESK_TEST_BROWSER || [
  join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
  join(process.env.ProgramFiles ?? 'C:\\Program Files', 'Google', 'Chrome', 'Application', 'chrome.exe'),
].find(p => p && existsSync(p))
if (!browser || !existsSync(browser)) throw new Error(webview ? 'Build the native viewer first' : 'Install Edge/Chrome or set REMOTEDESK_TEST_BROWSER')
const dir = await mkdtemp(join(tmpdir(), 'remotedesk-browser-peer-'))
const hardware = process.argv.includes('--hardware')
const videoMode = webview || hardware || process.argv.includes('--video')
const lateInput = videoMode && process.argv.includes('--late-input')
const restart = videoMode && process.argv.includes('--restart')
const children = []
let server
let completed = false
let resolveResult, rejectResult
const result = new Promise((resolve, reject) => { resolveResult = resolve; rejectResult = reject })
void result.catch(() => {})
const page = `<!doctype html><meta charset="utf-8"><title>RemoteDesk diagnostic test</title><body>
<script type="module">
const signal = AbortSignal.timeout(20000);
let peer, dc, step = 'prepare', decoded = 0, packets = 0;
try {
  peer = new RTCPeerConnection({iceServers: [], bundlePolicy:'max-bundle'});
  const videoMode = ${videoMode};
  let opened, ack, video, keyboardVersion = 0;
  if (videoMode) {
    video = document.createElement('video');
    video.autoplay = true; video.muted = true; video.playsInline = true;
    document.body.appendChild(video);
    peer.ontrack = event => { video.srcObject = new MediaStream([event.track]); void video.play().catch(() => {}); };
    const transceiver = peer.addTransceiver('video', {direction:'recvonly'});
    const codecs = RTCRtpReceiver.getCapabilities('video').codecs.filter(codec => codec.mimeType.toLowerCase() === 'video/h264' && /packetization-mode=1(?:;|$)/.test(codec.sdpFmtpLine ?? '') && /profile-level-id=42e01f(?:;|$)/i.test(codec.sdpFmtpLine ?? ''));
    if (!codecs.length) throw new Error('H264 constrained baseline not supported');
    transceiver.setCodecPreferences(codecs);
    dc = peer.createDataChannel('desktop-input-v1', {ordered:true});
    dc.onmessage = event => { if (event.data === '{"keyboard":2}') keyboardVersion = 2; };
    opened = new Promise(resolve => dc.onopen = resolve);
  } else {
    dc = peer.createDataChannel('diagnostic');
    opened = new Promise(resolve => dc.onopen = resolve);
    ack = new Promise(resolve => dc.onmessage = event => resolve(event.data));
  }
  const fragment = value => value.split('a=ice-ufrag:')[1]?.split(/\\s/)[0];
  async function negotiate(restart) {
    step = restart ? 'restart' : 'offer';
    const gathered = new Promise(resolve => { peer.onicecandidate = event => { if (!event.candidate) resolve(); }; });
    await peer.setLocalDescription(await peer.createOffer({iceRestart:restart}));
    await Promise.race([gathered, new Promise((_,reject) => signal.addEventListener('abort',reject,{once:true}))]);
    const published = await fetch(restart?'/restart':'/offer', {method:'POST', body:peer.localDescription.sdp, signal});
    if (!published.ok) throw new Error('offer rejected');
    step = restart ? 'restarted' : 'answer';
    while (true) {
      const response = await fetch(restart?'/restarted':'/answer', {signal, cache:'no-store'});
      if (response.status === 200) {
        const sdp = await response.text();
        if (restart && fragment(sdp) === fragment(peer.remoteDescription.sdp)) throw Error('ICE did not restart');
        if (restart) {
          const candidates = sdp.split(/\\r?\\n/).filter(line=>line.startsWith('a=candidate:'));
          await peer.setRemoteDescription({type:'answer',sdp:sdp.replace(/^a=(?:candidate:.*|end-of-candidates)\\r?\\n/gm,'')});
          for (const line of candidates) await peer.addIceCandidate({candidate:line.slice(2),sdpMid:'0',sdpMLineIndex:0,usernameFragment:fragment(sdp)});
        } else await peer.setRemoteDescription({type:'answer',sdp});
        break;
      }
      if (response.status !== 204) throw new Error('answer rejected');
      await new Promise(resolve => setTimeout(resolve,150));
    }
  }
  await negotiate(false);
  if (videoMode) {
    step = 'channel-open';
    await Promise.race([opened, new Promise((_,reject) => signal.addEventListener('abort',reject,{once:true}))]);
    while ((peer.connectionState !== 'connected' || keyboardVersion !== 2) && !signal.aborted) await new Promise(resolve => setTimeout(resolve,25));
    signal.throwIfAborted();
    step = 'input';
    // A user can open the keyboard well after the first six-second lease.
    if (${lateInput}) await new Promise(resolve=>setTimeout(resolve,6500));
    // Release is idempotent. Re-send it until the test host is connected and has accepted the message.
    while (true) {
      dc.send(JSON.stringify({t:'release'}));
      const receipt = await fetch('/input-received',{signal,cache:'no-store'});
      if (receipt.status === 200) break;
      if (receipt.status !== 204) throw new Error('input rejected');
      await new Promise(resolve => setTimeout(resolve,100));
    }
    if (${restart}) {
      // A browser can report connected while still selecting the pre-restart path.
      const selected = async () => [...(await peer.getStats()).values()].find(s=>s.type==='transport')?.selectedCandidatePairId;
      const oldPair = await selected();
      if (!oldPair) throw Error('missing initial ICE pair');
      await negotiate(true);
      step = 'recovery';
      while (!signal.aborted) {
        const pair = await selected();
        const path = peer.getReceivers()[0].transport.iceTransport.getSelectedCandidatePair();
        if (pair && pair !== oldPair && peer.connectionState === 'connected' &&
            ['connected','completed'].includes(peer.iceConnectionState) &&
            path?.local.usernameFragment === fragment(peer.localDescription.sdp) &&
            path?.remote.usernameFragment === fragment(peer.remoteDescription.sdp)) break;
        await new Promise(resolve=>setTimeout(resolve,50));
      }
      signal.throwIfAborted();
      dc.send(JSON.stringify({iceGeneration:1}));
      dc.send(JSON.stringify({t:'release'}));
      while (true) {
        const receipt = await fetch('/recovered',{signal,cache:'no-store'});
        if (receipt.status === 200) break;
        if (receipt.status !== 204) throw Error('restart rejected');
        await new Promise(resolve=>setTimeout(resolve,100));
      }
    }
    step = 'decode';
    let verified = false;
    while (!signal.aborted) {
      const stats = await peer.getStats();
      const inbound = [...stats.values()].find(r => r.type === 'inbound-rtp' && (r.kind === 'video' || r.mediaType === 'video' || Number.isFinite(r.framesDecoded)));
      decoded = inbound?.framesDecoded ?? 0;
      packets = inbound?.packetsReceived ?? 0;
      if (inbound && inbound.framesDecoded >= 15 && inbound.frameWidth === 1280 && inbound.frameHeight === 720 && video.videoWidth === 1280 && video.videoHeight === 720) {
        step = 'selected-pair';
        const transport = [...stats.values()].find(report => report.type === 'transport' && report.selectedCandidatePairId);
        const pair = stats.get(transport?.selectedCandidatePairId);
        const kinds = [stats.get(pair?.localCandidateId)?.candidateType, stats.get(pair?.remoteCandidateId)?.candidateType];
        if (!kinds.every(kind => kind && kind !== 'relay')) throw new Error('expected selected direct ICE pair');
        const response = await fetch('/result', {method:'POST',body:'PASS:'+inbound.framesDecoded+':1280:720',signal});
        if (!response.ok) throw new Error('result rejected');
        verified = true; break;
      }
      await new Promise(resolve => setTimeout(resolve,150));
    }
    if (!verified) throw new Error('video decode timed out');
  } else {
    step = 'probe';
    await opened;
    dc.send('remotedesk-network-probe-v1');
    if (await ack !== 'remotedesk-network-probe-ack-v1') throw new Error('bad acknowledgement');
    await fetch('/result', {method:'POST',body:'PASS',signal});
  }
} catch {
  const state = peer?.connectionState ?? 'unknown';
  const channel = dc?.readyState ?? 'unknown';
  await fetch('/result', {method:'POST',body:['FAIL',step,state,channel,decoded,packets].join(':'),signal:AbortSignal.timeout(2000)}).catch(() => {});
} finally {
  dc?.close();
  peer?.close();
}
</script>`
function hostPort(sdp) {
  const ports = new Set()
  for (const line of sdp.split(/\r?\n/)) {
    const match = /^a=candidate:\S+ 1 udp \d+ \S+ (\d+) typ host\b/i.exec(line)
    if (match) ports.add(match[1])
  }
  assert.ok(ports.size === 1, 'Expected one session port for UDP host candidates')
  return ports.values().next().value
}
async function body(req, limit) {
  let total = 0
  const chunks = []
  for await (const chunk of req) {
    total += chunk.length
    if (total > limit) throw new Error('request too large')
    chunks.push(chunk)
  }
  return Buffer.concat(chunks).toString('utf8')
}
function ownedProcess(file, args, env = process.env) {
  const child = spawn(file, args, { env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  children.push(child)
  // Drain output without logging SDP or unrelated browser diagnostics.
  child.stdout.resume(); child.stderr.resume()
  return child
}
function exit(child) {
  return new Promise((resolve, reject) => {
    child.once('error', reject)
    child.once('exit', code => resolve(code))
  })
}
function stopOwned(child) {
  if (child.pid && child.exitCode === null && child.signalCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore', timeout: 5000 })
  }
}
try {
  if (restart) buildContract(dir)
  let hasOffer = false, hasRestart = false
  let inputReads = 0
  server = createServer(async (req, res) => {
    res.setHeader('Cache-Control', 'no-store')
    try {
      if (webview && req.method === 'GET' && req.url === '/api/v1/status') {
        res.setHeader('Content-Type','application/json')
        res.end(JSON.stringify({service:'remotedesk',status:'ok',stage:'desktop',remoteAccess:true}));return
      }
      if (req.method === 'GET' && req.url === (webview ? '/?client=native':'/')) {
        res.setHeader('Content-Type','text/html; charset=utf-8'); res.end(page); return
      }
      if (req.method === 'POST' && ((req.url === '/offer' && !hasOffer) || (restart && req.url === '/restart' && hasOffer && !hasRestart))) {
        if (req.url === '/restart') hasRestart = true
        else hasOffer = true
        const offer = await body(req,7000)
        await writeFile(join(dir,'offer.tmp'),offer,{flag:'wx'})
        await rename(join(dir,'offer.tmp'),join(dir,req.url === '/offer' ? 'offer.sdp' : 'restart.sdp'))
        res.writeHead(201).end(); return
      }
      if (req.method === 'GET' && (req.url === '/answer' || (restart && req.url === '/restarted'))) {
        try {
          const answer = await readFile(join(dir,req.url === '/answer' ? 'answer.sdp' : 'restarted.sdp'))
          assert.ok(answer.length <= 7000)
          if (req.url === '/restarted') {
            const [offer,initial,restartOffer] = await Promise.all(['offer','answer','restart'].map(name=>readFile(join(dir,name+'.sdp'),'utf8')))
            const candidates = offer.split(/\r?\n/).filter(line=>line.startsWith('a=candidate:')).slice(0,8)
              .map(line=>({candidate:line.slice(2),sdpMid:'0',sdpMLineIndex:0}))
            assert.ok(hostPort(initial) === hostPort(answer.toString()), 'Agent changed UDP port during host-only restart')
            verifyContract(dir,{scope:'control',directOnly:true,offer,answer:initial,restartOffer,restartAnswer:answer.toString(),candidates})
          }
          res.writeHead(200,{'Content-Type':'text/plain'}).end(answer)
        } catch (e) {
          if (e.code === 'ENOENT') res.writeHead(204).end()
          else throw e
        }
        return
      }
      if (req.method === 'GET' && req.url === '/recovered' && restart) {
        res.writeHead(existsSync(join(dir,'recovered')) ? 200 : 204).end(); return
      }
      if (req.method === 'GET' && req.url === '/input-received' && videoMode) {
        inputReads++
        res.writeHead(existsSync(join(dir,'input-received')) ? 200 : 204).end(); return
      }
      if (req.method === 'POST' && req.url === '/result') {
        const value = await body(req,80)
        res.writeHead(204).end()
        if (!completed) {
          completed = true
          const match = /^PASS:(\d+):1280:720$/.exec(value)
          if (videoMode && match && Number(match[1]) >= 15 && Number(match[1]) <= 30) {
            await writeFile(join(dir,'decoded'), 'ok', {flag:'wx'})
            console.log('H264_DECODED_FRAMES='+match[1]+' WIDTH=1280 HEIGHT=720')
            resolveResult()
          } else if (!videoMode && value === 'PASS') resolveResult()
          else {
            const detail = /^FAIL:(prepare|offer|answer|restart|restarted|recovery|decode|selected-pair|channel-open|input|probe):(new|connecting|connected|disconnected|failed|closed|unknown):(connecting|open|closing|closed|unknown):(\d+):(\d+)$/.exec(value)
            const receipt = videoMode ? ', input polls='+inputReads+', native receipt='+existsSync(join(dir,'input-received')) : ''
            rejectResult(new Error(detail ? 'Browser WebRTC probe failed at '+detail[1]+' (state='+detail[2]+', channel='+detail[3]+', decoded='+detail[4]+', packets='+detail[5]+receipt+')' : 'Browser WebRTC probe failed'))
          }
        }
        return
      }
      res.writeHead(404).end()
    } catch (error) {
      res.writeHead(400).end()
      rejectResult(error instanceof assert.AssertionError ? error : new Error('Diagnostic fixture request failed'))
    }
  })
  server.requestTimeout = 5000
  await new Promise((resolve,reject) => { server.once('error',reject); server.listen(0,'127.0.0.1',resolve) })
  const cargo = ownedProcess('cargo.exe',['test','-p','remotedesk-agent','--locked',videoMode ? 'browser_native_video' : 'browser_native_interop','--','--ignored','--nocapture'], {
    ...process.env, REMOTEDESK_BROWSER_PEER_DIR:dir, REMOTEDESK_FIXTURE_HARDWARE:hardware?'1':'0', CARGO_BUILD_JOBS:'2',
    REMOTEDESK_FIXTURE_RESTART:restart?'1':'0'
  })
  const cargoDone = exit(cargo)
  cargo.stderr.on('data', chunk => {
    const panic = /panicked at [^\r\n]+?([a-z_]+\.rs:\d+:\d+)/.exec(chunk.toString())
    if (panic) rejectResult(new Error('Native fixture failed at '+panic[1]))
  })
  void cargoDone.catch(rejectResult)
  // Wait for the native fixture to signal readiness before launching Chromium.
  const limit = Date.now()+60000
  while (!existsSync(join(dir,'ready'))) {
    if (cargo.exitCode !== null) throw new Error('Native fixture did not start')
    if (Date.now() > limit) throw new Error('Native fixture startup timed out')
    await new Promise(resolve=>setTimeout(resolve,150))
  }
  const port = server.address().port
  const origin='http://127.0.0.1:'+port
  const chrome = webview ? spawn(browser, [], {windowsHide:true,stdio:'ignore',env:{
    ...process.env,REMOTEDESK_ORIGIN:origin,WEBVIEW2_USER_DATA_FOLDER:join(dir,'profile')
  }}) : spawn(browser, [
    '--headless=new','--disable-gpu','--disable-background-networking','--disable-extensions','--no-proxy-server',
    '--no-first-run','--no-default-browser-check','--disable-sync',
    '--user-data-dir='+join(dir,'profile'), origin+'/'
  ], {windowsHide:true,stdio:'ignore'})
  children.push(chrome)
  chrome.once('error', rejectResult)
  let deadline
  const bounded=new Promise((_,reject)=>{
    deadline=setTimeout(()=>reject(new Error('Browser/native diagnostic timed out')),30000)
  })
  try {
    await Promise.race([bounded, Promise.all([
      result, cargoDone.then(code=>assert.equal(code,0,'Native peer must acknowledge and close'))
    ])])
    if(lateInput) console.log('LATE_INPUT_PASS: keyboard v2 and release after first lease interval')
    if(restart) console.log('ICE_RESTART_PASS: Go contract, new ICE credentials, same SCTP channel, fresh release and video')
    if(webview)console.log('WEBVIEW2_H264_PASS (Tauri, selected direct ICE pair, synthetic H.264 and release event)')
    else console.log(hardware ? 'BROWSER_HARDWARE_H264_PASS (hardware MFT, synthetic frames, selected direct ICE pair)' : videoMode ? 'BROWSER_NATIVE_H264_PASS (selected direct ICE pair; synthetic input parsed without injection)' : 'BROWSER_NATIVE_WEBRTC_PASS')
  } finally { clearTimeout(deadline) }
} finally {
  for (const child of children.reverse()) stopOwned(child)
  if (server) { server.closeAllConnections(); await new Promise(resolve=>server.close(resolve)) }
  stopBrowserProfile(join(dir,'profile'))
  await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
