import assert from 'node:assert/strict'
import { checkButtonLayout } from './viewer-controls.mjs'
import { createRequire } from 'node:module'
import { existsSync } from 'node:fs'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

// This peer uses the real binary transport and conversion code with a
// per-test memory clipboard. The browser cannot read the user's clipboard.
export async function checkClipboard({browse,evaluate,waitFor,menu,escape,click,verified,root,destination,until}) {
  const button=text=>evaluate(`[...document.querySelectorAll('.clipboard-panel button')].find(b=>b.textContent.trim()===${JSON.stringify(text)}).click()`)
  const open=async()=>{
    await escape();await menu();await click('[data-page=clipboard]')
    await waitFor("!!document.querySelector('.clipboard-panel textarea')",'clipboard')
  }
  const mode=value=>evaluate(`(() => {
    const el=document.querySelector('.clipboard-panel select')
    el.value=${JSON.stringify(value)};el.dispatchEvent(new Event('change',{bubbles:true}))
  })()`)
  const setText=expression=>evaluate(`(() => {
    const el=document.querySelector('.clipboard-panel textarea')
    el.value=${expression};el.dispatchEvent(new Event('input',{bubbles:true}))
  })()`)
  const status=text=>waitFor(`document.querySelector('.clipboard-panel [role=status]')?.textContent.includes(${JSON.stringify(text)})`,'clipboard status '+text)
  await evaluate(`Object.defineProperty(navigator,'clipboard',{configurable:true,value:{
    readText:async()=>{throw new DOMException('deny','NotAllowedError')},
    writeText:async()=>{throw new DOMException('deny','NotAllowedError')},
  }});true`)
  await open()
  await checkButtonLayout(evaluate)
  await button('Вставить здесь')
  await waitFor("document.querySelector('.clipboard-panel [role=alert]')?.textContent.includes('вручную')",'denied clipboard read')
  await setText("'Я'.repeat(33000)")
  await button('В буфер ПК')
  await waitFor("document.querySelector('.clipboard-panel [role=alert]')?.textContent.includes('64 КиБ')",'UTF-8 limit')
  const sample="'абв Windows 🌍'.repeat(1600)"
  await setText(sample)
  await button('В буфер ПК'); await status('Скопировано в буфер Windows')
  await setText("''")
  await button('Получить с ПК'); await status('Получено')
  assert.ok(await evaluate("document.querySelector('.clipboard-panel textarea').value==="+sample))
  await button('Копировать здесь')
  await waitFor("document.querySelector('.clipboard-panel [role=alert]')?.textContent.includes('вручную')",'denied clipboard write')
  await open()
  assert.equal(await evaluate("document.querySelector('.clipboard-panel textarea').value"),'')
  await mode('png')
  await evaluate(`(async () => {
    const canvas=document.createElement('canvas')
    canvas.width=40;canvas.height=15
    const ctx=canvas.getContext('2d')
    ctx.fillStyle='#12ad64';ctx.fillRect(0,0,40,15)
    const blob=await new Promise(resolve=>canvas.toBlob(resolve,'image/png'))
    const dt=new DataTransfer()
    dt.items.add(new File([blob],'color.png',{type:'image/png'}))
    const picker=document.querySelector('.clipboard-panel input[type=file]')
    picker.files=dt.files;picker.dispatchEvent(new Event('change',{bubbles:true}))
    return true
  })()`)
  await status('Проверьте изображение')
  await button('В буфер ПК'); await status('Скопировано в буфер Windows')
  await mode('text'); await mode('png')
  assert.equal(await evaluate("!!document.querySelector('.clipboard-panel img')"),false)
  await button('Получить с ПК'); await status('Получено')
  await waitFor("document.querySelector('.clipboard-panel img')?.naturalWidth===40",'image receipt')
  assert.deepEqual(await evaluate(`(() => {
    const ctx=document.createElement('canvas').getContext('2d')
    ctx.drawImage(document.querySelector('.clipboard-panel img'),0,0)
    return Array.from(ctx.getImageData(1,1,1,1).data)
  })()`),[18,173,100,255])
  await checkButtonLayout(evaluate)
  await mode('files')
  await checkButtonLayout(evaluate)
  await evaluate(`(() => {
    const dt=new DataTransfer()
    dt.items.add(new File(['paste bytes'],'from-paste.txt'))
    document.querySelector('.clipboard-panel textarea').dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true}))
  })()`)
  assert.ok(!existsSync(join(root,'from-paste.txt')))
  await button('Загрузить в RemoteDesk Share')
  await verified('clipboard file upload')
  await browse()
  assert.equal(await readFile(join(root,'from-paste.txt'),'utf8'),'paste bytes')
  await waitFor("!!document.querySelector('[aria-label=\"Копировать в буфер Windows from-paste.txt\"]')",'clipboard file action')
  await click('[aria-label="Копировать в буфер Windows from-paste.txt"]')
  await waitFor("document.querySelector('.file-panel')?.textContent.includes('Скопировано в буфер Windows')",'Windows file copy')
  await open(); await mode('files')
  await button('Получить список из буфера ПК'); await status('Получено')
  await button('from-paste.txt')
  await until(()=>existsSync(join(destination,'from-paste.txt')))
  assert.equal(await readFile(join(destination,'from-paste.txt'),'utf8'),'paste bytes')
  console.log('CLIPBOARD_PEER_PASS: isolated buffers, permission denial, manual multi-chunk text, PNG pixels and explicit files')
}

export async function checkFolders({browse,click,waitFor,evaluate,root,destination,selection,pick,verified,until,latest}) {
  const { unzipSync } = createRequire(new URL('../apps/web/package.json',import.meta.url))('fflate')
  const folder='Набор'
  await mkdir(join(selection,folder,'child'),{recursive:true})
  await writeFile(join(selection,folder,'child','one.txt'),'данные')
  await writeFile(join(selection,folder,'empty.txt'),'')
  await pick(folder,true)
  await waitFor("document.querySelectorAll('.transfer').length>1 && [...document.querySelectorAll('.transfer')].some(el=>el.textContent.includes('one.txt'))",'folder pick')
  await waitFor("[...document.querySelectorAll('.transfer')].filter(el=>el.textContent.includes('Набор') && el.querySelector('progress')).every(el=>el.textContent.includes('SHA-256'))",'folder upload')
  assert.equal(await readFile(join(root,folder,'child','one.txt'),'utf8'),'данные')
  assert.equal((await readFile(join(root,folder,'empty.txt'))).length,0)
  await browse()
  await waitFor("document.querySelector('.folder-entry')?.textContent.trim()==='Набор'",'folder')
  await click('.folder-entry')
  await waitFor("document.querySelector('.file-list')?.textContent.includes('child')",'subfolder')
  await evaluate(`(() => {
    const field=document.querySelector('.file-form input')
    field.value='blank';field.dispatchEvent(new Event('input',{bubbles:true}))
    field.form.requestSubmit()
  })()`)
  await waitFor("document.querySelector('.file-list')?.textContent.includes('blank')",'empty folder')
  await click('.breadcrumbs button')
  await waitFor("!!document.querySelector('[aria-label=\"Скачать ZIP Набор\"]')",'ZIP action')
  await click('[aria-label="Скачать ZIP Набор"]')
  await until(()=>existsSync(join(destination,folder+'.zip')),10000)
  const zip=unzipSync(await readFile(join(destination,folder+'.zip')))
  assert.equal(new TextDecoder().decode(zip['Набор/child/one.txt']),'данные')
  assert.equal(zip['Набор/empty.txt'].length,0)
  assert.equal(zip['Набор/blank/'].length,0)
  for(const rename of [false,true]) {
    await pick('exists.txt')
    await waitFor(latest+"?.querySelector('.end-session')",'conflict decision')
    if(!rename) {
      await evaluate(latest+".querySelector('.actions button').click()")
      await waitFor(latest+"?.textContent.includes('Пропущено')",'skip conflict')
    } else {
      await evaluate(`(() => {
        const field=${latest}.querySelector('input')
        field.value='renamed.txt';field.dispatchEvent(new Event('input',{bubbles:true}))
        field.form.requestSubmit()
      })()`)
      await verified('rename conflict')
      assert.equal(await readFile(join(root,'renamed.txt'),'utf8'),'replaced')
    }
    assert.equal(await readFile(join(root,'exists.txt'),'utf8'),'original')
  }
  console.log('FOLDERS_PEER_PASS: directory picker, nested and empty files, empty directory, ZIP, skip and rename')
}
