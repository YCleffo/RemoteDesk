import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import vm from 'node:vm'

const root = new URL('../apps/web/public/', import.meta.url)
const code = await readFile(new URL('sw.js', root), 'utf8')
function harness() {
  const handlers = new Map(), calls = []
  let fail = false, claimed = false
  const origin = 'https://remotedesk.test'
  // CacheStorage deliberately absent: the worker must not use it.
  vm.runInNewContext(code,{
    URL, Response,
    self: {location:{origin}, addEventListener:(name,fn)=>handlers.set(name,fn), clients:{claim:async()=>{claimed=true}}},
    fetch: async (request, options)=>{
      calls.push({request,options})
      if(fail) throw new TypeError('network')
      return {ok:true,network:true}
    }
  })
  async function activate() {
    let promise
    handlers.get('activate')({waitUntil:p=>{promise=p}})
    await promise
  }
  function request(path,method='GET',mode='navigate') {
    let response
    handlers.get('fetch')({request:{url:new URL(path,origin).href,method,mode},respondWith:p=>{response=p}})
    return response
  }
  return {calls,activate,request,fail:()=>{fail=true},claimed:()=>claimed,handlers}
}
test('activation needs no cache storage and claims the client',async()=>{
  const h=harness()
  await h.activate()
  assert.ok(h.claimed())
  assert.equal(h.handlers.has('install'),false)
  assert.equal(h.calls.length,0)
})
test('API, assets, foreign origins, query URLs and mutations bypass the worker',()=>{
  const h=harness()
  for(const [path,method,mode] of [['/api/v1/auth/me','GET','navigate'],['/api/v1/devices','GET','cors'],['/','POST','navigate'],['/assets/app.js','GET','cors'],['/?token=sample','GET','navigate'],['https://other.test/','GET','navigate'],['/','GET','cors']]){
    assert.equal(h.request(path,method,mode),undefined)
  }
  assert.equal(h.calls.length,0)
})
test('online navigation is network-first and only network failure uses the static page',async()=>{
  const h=harness()
  assert.equal((await h.request('/')).network,true)
  assert.equal(h.calls.at(-1).options.cache,'no-store')
  h.fail()
  const response=await h.request('/')
  assert.equal(response.status,503)
  assert.equal(response.headers.get('cache-control'),'no-store')
  const html=await response.text()
  assert.match(html,/<h1>Нет подключения<\/h1>/)
  assert.ok(!html.includes('<script')&&!html.includes('<form'))
})
test('manifest icons have their declared PNG dimensions',async()=>{
  const manifest=JSON.parse(await readFile(new URL('manifest.webmanifest',root),'utf8'))
  assert.equal(manifest.display,'standalone')
  assert.equal(manifest.start_url,'/')
  assert.equal(manifest.scope,'/')
  for(const icon of manifest.icons){
    const data=await readFile(new URL(icon.src.slice(1),root))
    assert.equal(data.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
    assert.equal(data.readUInt32BE(16)+'x'+data.readUInt32BE(20),icon.sizes)
  }
})
