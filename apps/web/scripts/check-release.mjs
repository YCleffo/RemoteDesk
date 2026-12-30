import assert from 'node:assert/strict'
import { readdir, readFile, lstat } from 'node:fs/promises'
import { join, relative, resolve } from 'node:path'

const root=resolve(process.env.REMOTEDESK_WEB_DIST ?? 'dist')
const files=[]
async function walk(dir){
  for(const entry of await readdir(dir,{withFileTypes:true})){
    const path=join(dir,entry.name)
    const stat=await lstat(path)
    assert.ok(!stat.isSymbolicLink(),'Unexpected symlink in web release')
    if(stat.isDirectory())await walk(path)
    else{
      assert.ok(stat.isFile(),'Unexpected release entry')
      files.push(relative(root,path).replaceAll('\\','/'))
    }
  }
}
await walk(root)
const fixed=['index.html','theme.js','manifest.webmanifest','sw.js','icons/icon-192.png','icons/icon-512.png']
for(const file of fixed)assert.ok(files.includes(file),'Missing release asset: '+file)
const assets=files.filter(file=>file.startsWith('assets/'))
assert.ok(assets.some(file=>file.endsWith('.js'))&&assets.some(file=>file.endsWith('.css')),'Missing compiled bundle')
for(const file of files){
  assert.ok(fixed.includes(file)||/^assets\/[A-Za-z0-9_-]+\.(js|css)$/.test(file),'Unexpected release file: '+file)
  if(/\.(js|css|html|webmanifest)$/.test(file)){
    const text=await readFile(join(root,file),'utf8')
    assert.ok(!/sourceMappingURL\s*=/.test(text),'Source map reference: '+file)
    assert.ok(!/-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----/.test(text),'Private key marker in release: '+file)
  }
}
const manifest=JSON.parse(await readFile(join(root,'manifest.webmanifest'),'utf8'))
assert.equal(manifest.scope,'/')
assert.equal(manifest.start_url,'/')
const html=await readFile(join(root,'index.html'),'utf8')
for(const path of html.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g)){
  assert.ok(files.includes(path[1].slice(1)),'Broken compiled asset reference')
}
assert.ok(!html.includes('/src/main.ts'),'Development entry leaked into build')
console.log('WEB_RELEASE_LAYOUT_PASS: '+files.length+' allowed static files')
