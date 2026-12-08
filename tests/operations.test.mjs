import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
const project=process.env.REMOTEDESK_TEST_PROJECT
const base=process.env.REMOTEDESK_TEST_URL
if(process.env.GITHUB_ACTIONS!=='true' || project!=='remotedesk-ci' || base!=='http://127.0.0.1:18780') {
  throw new Error('Use only the dedicated RemoteDesk disposable integration stack')
}
function docker(args,{allowFailure=false}={}){
  const r=spawnSync('docker',args,{encoding:'utf8',timeout:45000,windowsHide:true,maxBuffer:1024*1024})
  if(r.error)throw new Error('Docker operation failed')
  if(!allowFailure && r.status!==0)throw new Error('Docker operation returned nonzero: '+args[0])
  return r
}
const compose=(args,opts)=>docker(['compose','-p',project,...args],opts)
async function get(path){
  return fetch(base+path,{cache:'no-store',signal:AbortSignal.timeout(6000)})
}
async function ready(expected){
  const deadline=Date.now()+30000
  while(Date.now()<deadline){
    try{if((await get('/readyz')).status===expected)return}catch{}
    await new Promise(resolve=>setTimeout(resolve,300))
  }
  throw new Error('Readiness did not reach '+expected)
}
test('release container boundary and fail-closed startup',()=>{
  const cid=compose(['ps','-q','server']).stdout.trim()
  assert.match(cid,/^[a-f0-9]{12,64}$/)
  const fields=docker(['inspect','--format','{{json .Config.User}}|{{json .HostConfig.ReadonlyRootfs}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PidsLimit}}|{{json .HostConfig.PortBindings}}|{{json (index .Config.Labels "com.docker.compose.project")}}',cid]).stdout.trim().split('|').map(v=>JSON.parse(v))
  assert.equal(fields[0],'65532:65532')
  assert.equal(fields[1],true)
  assert.ok(fields[2].includes('ALL'))
  assert.ok(fields[3].includes('no-new-privileges:true'))
  assert.equal(fields[4],128)
  assert.deepEqual(fields[5],{'8080/tcp':[{HostIp:'127.0.0.1',HostPort:'18780'}]})
  assert.equal(fields[6],project)
  assert.equal(compose(['exec','-T','server','/server','healthcheck']).status,0)
  const denied=compose(['run','--rm','--no-deps','-e','REMOTEDESK_DEV_MODE=0','server'],{allowFailure:true})
  assert.equal(denied.status,1)
  assert.match(denied.stderr+denied.stdout,/configuration denied/)
})
test('database outage changes readiness but not liveness, then recovers',async()=>{
  await ready(200)
  const db=compose(['ps','-q','db']).stdout.trim()
  assert.match(db,/^[a-f0-9]{12,64}$/)
  const owner=docker(['inspect','--format','{{index .Config.Labels "com.docker.compose.project"}}',db]).stdout.trim()
  assert.equal(owner,project)
  try {
    compose(['stop','-t','5','db'])
    await ready(503)
    assert.equal((await get('/healthz')).status,200)
    assert.equal((await get('/api/v1/status')).status,503)
    assert.equal(compose(['exec','-T','server','/server','healthcheck'],{allowFailure:true}).status,1)
  } finally {
    compose(['start','db'])
    await ready(200)
  }
  assert.equal(compose(['exec','-T','server','/server','healthcheck']).status,0)
})
