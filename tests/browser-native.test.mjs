import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { spawn, spawnSync } from 'node:child_process'
import { mkdtemp, writeFile, readFile, rename, rm } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

if (process.platform !== 'win32') throw new Error('Windows is required')
const browser = [
  process.env.REMOTEDESK_TEST_BROWSER,
  join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
  join(process.env.ProgramFiles ?? 'C:\\Program Files', 'Google', 'Chrome', 'Application', 'chrome.exe'),
].find(p => p && existsSync(p))
if (!browser) throw new Error('Install Edge/Chrome or set REMOTEDESK_TEST_BROWSER')
const dir = await mkdtemp(join(tmpdir(), 'remotedesk-browser-peer-'))
const videoMode = process.argv.includes('--video')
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
  peer = new RTCPeerConnection({iceServers: []});
  const videoMode = ${videoMode};
  let opened, ack, video;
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
    opened = new Promise(resolve => dc.onopen = resolve);
  } else {
    dc = peer.createDataChannel('diagnostic');
    opened = new Promise(resolve => dc.onopen = resolve);
    ack = new Promise(resolve => dc.onmessage = event => resolve(event.data));
  }
  step = 'offer';
  await peer.setLocalDescription(await peer.createOffer());
  if (peer.iceGatheringState !== 'complete') await new Promise(resolve => {
    peer.onicegatheringstatechange = () => { if (peer.iceGatheringState === 'complete') resolve(); };
    peer.onicegatheringstatechange();
  });
  const published = await fetch('/offer', {method:'POST', body:peer.localDescription.sdp, signal});
  if (!published.ok) throw new Error('offer rejected');
  step = 'answer';
  while (true) {
    const response = await fetch('/answer', {signal, cache:'no-store'});
    if (response.status === 200) { await peer.setRemoteDescription({type:'answer',sdp:await response.text()}); break; }
    if (response.status !== 204) throw new Error('answer rejected');
    await new Promise(resolve => setTimeout(resolve,150));
  }
  if (videoMode) {
    step = 'channel-open';
    await Promise.race([opened, new Promise((_,reject) => signal.addEventListener('abort',reject,{once:true}))]);
    while (peer.connectionState !== 'connected' && !signal.aborted) await new Promise(resolve => setTimeout(resolve,25));
    signal.throwIfAborted();
    step = 'input';
    // Release is idempotent. Re-send it until the test host is connected and has accepted the message.
    while (true) {
      dc.send(JSON.stringify({t:'release'}));
      const receipt = await fetch('/input-received',{signal,cache:'no-store'});
      if (receipt.status === 200) break;
      if (receipt.status !== 204) throw new Error('input rejected');
      await new Promise(resolve => setTimeout(resolve,100));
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
function stopProfile() {
  // Edge may launch a child browser and exit its initial process. Match only
  // the unique profile created for this invocation; never close user browsers.
  const cleanup = spawnSync('powershell.exe', ['-NoProfile','-NonInteractive','-Command',
    "$p=$env:REMOTEDESK_OWNED_PROFILE; if(!$p){exit 1}; Get-CimInstance Win32_Process -Filter \"Name='msedge.exe' OR Name='chrome.exe'\" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($p) } | ForEach-Object { Stop-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }"
  ], { env: {...process.env, REMOTEDESK_OWNED_PROFILE:join(dir,'profile')}, windowsHide:true, stdio:'ignore',timeout:10000 })
  if (cleanup.error || cleanup.status !== 0) throw new Error('Owned browser cleanup failed')
}
function stopOwned(child) {
  if (child.pid && child.exitCode === null && child.signalCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore', timeout: 5000 })
  }
}
try {
  let hasOffer = false
  let inputReads = 0
  server = createServer(async (req, res) => {
    res.setHeader('Cache-Control', 'no-store')
    try {
      if (req.method === 'GET' && req.url === '/') {
        res.setHeader('Content-Type','text/html; charset=utf-8'); res.end(page); return
      }
      if (req.method === 'POST' && req.url === '/offer' && !hasOffer) {
        const offer = await body(req,7000)
        hasOffer = true
        await writeFile(join(dir,'offer.tmp'),offer,{flag:'wx'})
        await rename(join(dir,'offer.tmp'),join(dir,'offer.sdp'))
        res.writeHead(201).end(); return
      }
      if (req.method === 'GET' && req.url === '/answer') {
        try {
          const answer = await readFile(join(dir,'answer.sdp'))
          assert.ok(answer.length <= 7000)
          res.writeHead(200,{'Content-Type':'text/plain'}).end(answer)
        } catch (e) {
          if (e.code === 'ENOENT') res.writeHead(204).end()
          else throw e
        }
        return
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
            const detail = /^FAIL:(prepare|offer|answer|decode|selected-pair|channel-open|input|probe):(new|connecting|connected|disconnected|failed|closed|unknown):(connecting|open|closing|closed|unknown):(\d+):(\d+)$/.exec(value)
            const receipt = videoMode ? ', input polls='+inputReads+', native receipt='+existsSync(join(dir,'input-received')) : ''
            rejectResult(new Error(detail ? 'Browser WebRTC probe failed at '+detail[1]+' (state='+detail[2]+', channel='+detail[3]+', decoded='+detail[4]+', packets='+detail[5]+receipt+')' : 'Browser WebRTC probe failed'))
          }
        }
        return
      }
      res.writeHead(404).end()
    } catch { res.writeHead(400).end(); rejectResult(new Error('Diagnostic fixture request failed')) }
  })
  server.requestTimeout = 5000
  await new Promise((resolve,reject) => { server.once('error',reject); server.listen(0,'127.0.0.1',resolve) })
  const cargo = ownedProcess('cargo.exe',['test','-p','remotedesk-agent','--locked',videoMode ? 'browser_native_video' : 'browser_native_interop','--','--ignored'], {
    ...process.env, REMOTEDESK_BROWSER_PEER_DIR:dir, CARGO_BUILD_JOBS:'2'
  })
  const cargoDone = exit(cargo)
  void cargoDone.catch(rejectResult)
  // Wait for the native fixture to signal readiness before launching Chromium.
  const limit = Date.now()+60000
  while (!existsSync(join(dir,'ready'))) {
    if (cargo.exitCode !== null) throw new Error('Native fixture did not start')
    if (Date.now() > limit) throw new Error('Native fixture startup timed out')
    await new Promise(resolve=>setTimeout(resolve,150))
  }
  const port = server.address().port
  const chrome = spawn(browser, [
    '--headless=new','--disable-gpu','--disable-background-networking','--disable-extensions','--no-proxy-server',
    '--no-first-run','--no-default-browser-check','--disable-sync',
    '--user-data-dir='+join(dir,'profile'), 'http://127.0.0.1:'+port+'/'
  ], {windowsHide:true,stdio:'ignore'})
  children.push(chrome)
  chrome.once('error', rejectResult)
  const deadline = setTimeout(()=>rejectResult(new Error('Browser/native diagnostic timed out')),30000)
  try {
    await result
    assert.equal(await cargoDone,0,'Native peer must acknowledge and close')
    console.log(videoMode ? 'BROWSER_NATIVE_H264_PASS (selected direct ICE pair; synthetic input parsed without injection)' : 'BROWSER_NATIVE_WEBRTC_PASS')
  } finally { clearTimeout(deadline) }
} finally {
  for (const child of children.reverse()) stopOwned(child)
  stopProfile()
  if (server) { server.closeAllConnections(); await new Promise(resolve=>server.close(resolve)) }
  await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
