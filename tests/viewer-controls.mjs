import assert from 'node:assert/strict'
import { checkGestures } from './viewer-gestures.mjs'

// Measure the rendered label rather than inferring fit from font metrics.
export async function checkButtonLayout(evaluate) {
  const failures=await evaluate(`(() => {
    const root=document.documentElement
    const pane=document.querySelector('dialog:modal')??root
    const initial=root.dataset.density
    const failures=[]
    try {
      for(const density of ['normal','roomy','compact']) {
        root.dataset.density=density
        const issue=label=>failures.push([innerWidth,density,label])
        if(pane.scrollWidth>pane.clientWidth+1 || root.scrollWidth>innerWidth) issue('horizontal overflow')
        for(const button of pane.querySelectorAll('button,.button')) {
          const rect=button.getBoundingClientRect()
          if(!rect.width || button.matches('.folder-entry,.breadcrumbs button,.clipboard-entry'))continue
          const text=[...button.childNodes].find(node=>node.nodeType===3 && node.textContent.trim())
          const range=document.createRange()
          if(text)range.selectNodeContents(text)
          const label=button.textContent.trim() || button.getAttribute('aria-label')
          if((text && range.getClientRects().length>1) || button.scrollWidth>button.clientWidth+1) issue('label '+label)
          if(innerWidth<=760 && (rect.width<43.95 || rect.height<43.95))issue('touch '+label)
          if(button.matches('.actions > button:not(.icon-button), .auth-actions > button, .file-form button')) {
            const container=button.parentElement
            const others=[...container.children].filter(el=>el!==button&&el.offsetWidth&&Math.abs(el.getBoundingClientRect().y-rect.y)<2)
            if(!others.length&&rect.width+1<container.clientWidth) issue('unfilled row '+label)
          }
        }
      }
    } finally { root.dataset.density=initial }
    return failures
  })()`)
  assert.deepEqual(failures,[],'Buttons should fit their labels and fill an otherwise empty row')
}

function select(evaluate, selector, value) {
  return evaluate(`(() => {
    const e=document.querySelector(${JSON.stringify(selector)})
    e.value=${JSON.stringify(value)}
    e.dispatchEvent(new Event('change',{bubbles:true}))
  })()`)
}
export async function checkThemes({evaluate,cdp,until}) {
  const palette=()=>evaluate("document.documentElement.dataset.palette")
  const system=value=>cdp('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value}]})
  const set=value=>select(evaluate,'.auth-main .theme-setting select',value)
  await system('dark')
  await until(async()=>await palette()==='dark')
  await set('light')
  await until(async()=>await palette()==='light')
  await system('light'); await system('dark')
  assert.equal(await palette(),'light')
  await set('system')
  await until(async()=>await palette()==='dark')
  await system('light')
  await until(async()=>await palette()==='light')
  await set('dark')
  await until(async()=>await palette()==='dark')
}

export async function checkSettings({evaluate, cdp, afterReload=false}) {
  const click=selector=>evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`)
  const pane='.profile-dialog'
  const close=()=>click(pane+' [aria-label="Закрыть профиль"]')
  const back=()=>click(pane+' [aria-label="Назад в профиль"]')
  const layout=()=>evaluate(`(() => {
    const pane=document.querySelector('.profile-dialog')
    const controls=[...pane.querySelectorAll('button,select,input:not([type=checkbox]),.check-option')]
    return [document.documentElement.scrollWidth<=innerWidth,pane.scrollWidth<=pane.clientWidth+1,
      controls.every(e=>e.getBoundingClientRect().height>=44),pane.getBoundingClientRect().bottom<=innerHeight+1]
  })()`)
  const enter=value=>evaluate(`(() => {
    const e=document.querySelector('.profile-dialog input[name=accent]')
    e.value=${JSON.stringify(value)}
    e.dispatchEvent(new Event('input',{bubbles:true}))
  })()`)
  const prefs=()=>evaluate("JSON.parse(localStorage.getItem('remotedesk.connection.v1'))")
  await click('button[aria-label="Открыть профиль"]')
  await click('[data-settings=appearance]')
  if (afterReload) {
    assert.deepEqual(await evaluate("[document.documentElement.dataset.density,document.querySelector('input[name=accent]').value]"),['compact','#12c48f'])
    assert.equal((await prefs()).route,'tls')
    await click('.reset-appearance')
    assert.deepEqual(await evaluate("[document.documentElement.dataset.density,document.documentElement.dataset.accent,document.documentElement.dataset.theme]"),['normal','','system'])
    await select(evaluate,pane+' .theme-setting select','dark')
    await back()
    await click('[data-settings=connection]')
    assert.equal(await evaluate("document.querySelector('select[name=pointer]').value"),'trackpad')
    await click('.reset-connection')
    assert.equal((await prefs()).route,'auto')
    await close()
    console.log('SETTINGS_PASS: custom color, contrast, densities, 44px touch height, connection preferences, persistence and reset')
    return
  }
  for (const density of ['roomy','compact']) {
    await select(evaluate,'select[name=density]',density)
    assert.equal(await evaluate('document.documentElement.dataset.density'),density)
    assert.deepEqual(await layout(),[true,true,true,true],density+' at 320px')
  }
  for (const width of [280,320]) {
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:640,deviceScaleFactor:1,mobile:false})
    await checkButtonLayout(evaluate)
  }
  await enter('#000')
  assert.equal(await evaluate('document.documentElement.dataset.accent'),'#000000')
  assert.equal(await evaluate("!!document.querySelector('.contrast-note code')"),true)
  await enter('nope')
  assert.equal(await evaluate("document.querySelector('input[name=accent]').getAttribute('aria-invalid')"),'true')
  assert.equal(await evaluate('document.documentElement.dataset.accent'),'#000000')
  await click('.swatches [aria-label="Фиолетовый"]')
  assert.equal(await evaluate('document.documentElement.dataset.accent'),'#8854d8')
  await enter('#12C48F')
  assert.equal(await evaluate('document.documentElement.dataset.accent'),'#12c48f')
  await cdp('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:false})
  await back()
  assert.equal(await evaluate('document.activeElement.dataset.settings'),'appearance')
  await click('[data-settings=connection]')
  await select(evaluate,'select[name=route]','tls')
  await select(evaluate,'select[name=pointer]','trackpad')
  await select(evaluate,'select[name=bitrate]','1500')
  await select(evaluate,'select[name=fps]','24')
  assert.deepEqual(await layout(),[true,true,true,true])
  for (const width of [280,320]) {
    await cdp('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false})
    assert.deepEqual(await layout(),[true,true,true,true])
    await checkButtonLayout(evaluate)
  }
  assert.deepEqual(await prefs(),{route:'tls',pointer:'trackpad',fullscreen:true,profile:'auto',bitrate:'1500',fps:'24',software:false,buffer:'60'})
  await close()
}

export async function checkControls({evaluate,cdp,until,menu,escape,singleMenu}) {
  const dimensions=(width,height)=>cdp('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false})
  await until(()=>evaluate("document.querySelector('.viewer-device .primary')?.disabled === false"))
  await menu()
  await select(evaluate,'.viewer-dialog select','control')
  await escape()
  await evaluate("document.querySelector('.viewer-device .primary').click()")
  await until(()=>evaluate("document.querySelector('.remote-pointer')?.tabIndex===0"))
  await singleMenu()
  const keyboard=async()=>{
    await menu()
    await evaluate("document.querySelector('[data-page=keyboard]').click()")
    await until(()=>evaluate("!!document.querySelector('.viewer-dialog:modal .keyboard-panel')"))
  }
  await keyboard()
  const clickKey=code=>evaluate(`document.querySelector('[data-code=${code}]').click()`)
  const keyCount=()=>evaluate("document.querySelectorAll('.keycap').length")
  const togglePad=()=>evaluate("document.querySelector('.keyboard-settings button').click()")
  const section=name=>evaluate(`document.querySelector('[data-section=${name}]').click()`)
  const layout=async (width,height)=>{
    await dimensions(width,height)
    await evaluate('new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(true))))')
    const seen=new Set()
    for(const tab of width<=760?['fn','nav','pad','main']:[null]) {
      if(tab) await section(tab)
      await checkButtonLayout(evaluate)
      const box=await evaluate(`(() => {
      const pane=document.querySelector('.viewer-dialog')
      const rect=pane.getBoundingClientRect()
      const caps=[...pane.querySelectorAll('.keycap')].filter(k=>k.offsetWidth)
      const keys=caps.map(k=>k.getBoundingClientRect())
      const rectFor=code=>pane.querySelector('[data-code='+code+']').getBoundingClientRect()
      const arrows=!rectFor('ArrowUp').width || (rectFor('ArrowUp').x===rectFor('ArrowDown').x &&
        rectFor('ArrowUp').y<rectFor('ArrowDown').y && rectFor('ArrowRight').y===rectFor('ArrowLeft').y &&
        rectFor('ArrowLeft').x<rectFor('ArrowDown').x && rectFor('ArrowRight').x>rectFor('ArrowDown').x)
      return {codes:caps.map(k=>k.dataset.code),arrows,page:document.documentElement.scrollWidth<=innerWidth,panel:pane.scrollWidth<=pane.clientWidth+1,
        visible:rect.left>=0&&rect.top>=-1&&rect.right<=innerWidth+1&&rect.bottom<=innerHeight+1,
        widths:Math.min(...keys.map(r=>r.width)),heights:Math.min(...keys.map(r=>r.height)),
        right:!pane.querySelector('.keys-pad') || pane.querySelector('.keys-pad').getBoundingClientRect().left>=pane.querySelector('.keys-main').getBoundingClientRect().right}
    })()`)
      assert.ok(box.page && box.panel && box.visible && box.arrows && box.widths>=36 && box.heights>=44 && (width<1100 || box.right),'Keyboard layout '+width+'x'+height+': '+JSON.stringify(box))
      for(const code of box.codes) seen.add(code)
    }
    assert.equal(seen.size,104,'Every key may be reached at '+width+'x'+height)
  }
  assert.equal(await keyCount(),104)
  for (const [width,height] of [[1280,800],[1024,768],[1021,740],[844,390],[761,360],[760,360],[390,844],[280,560],[320,568]]) await layout(width,height)
  await togglePad()
  assert.equal(await keyCount(),87)
  assert.equal(await evaluate("!!document.querySelector('.keys-pad,[data-code=NumpadEnter]')"),false)
  await escape(); await keyboard()
  assert.equal(await keyCount(),87)
  await togglePad()
  await select(evaluate,'.keyboard-settings select','ru')
  assert.equal(await evaluate("document.querySelector('[data-code=KeyQ]').textContent"),'Й')
  await evaluate("fixtureInput.length=0")
  await clickKey('ControlLeft'); await clickKey('KeyC')
  assert.deepEqual(await evaluate('fixtureInput'),[
    {t:'key',code:'ControlLeft',down:true},{t:'key',code:'KeyC',down:true},
    {t:'key',code:'KeyC',down:false},{t:'key',code:'ControlLeft',down:false}])
  await section('pad')
  await clickKey('NumpadEnter')
  assert.deepEqual(await evaluate('fixtureInput.at(-1)'),{t:'key',code:'NumpadEnter',down:false})
  await clickKey('ControlLeft')
  await escape()
  assert.equal(await evaluate('fixtureInput.at(-1).t'),'release')
  await keyboard()
  await section('text')
  await evaluate(`(() => {
    const field=document.querySelector('.keyboard-text input')
    field.focus(); fixtureInput.length=0
    field.dispatchEvent(new KeyboardEvent('keydown',{code:'KeyA',bubbles:true}))
    field.value='Тест ABC';field.dispatchEvent(new Event('input',{bubbles:true}))
  })()`)
  await evaluate("document.querySelector('.keyboard-text').requestSubmit()")
  assert.deepEqual(await evaluate("fixtureInput.filter(e=>e.t!=='release')"),[{t:'text',text:'Тест ABC'}])
  await escape()
  await checkGestures({evaluate,cdp,until,menu,escape})
  await dimensions(1280,800)
  await cdp('Input.dispatchMouseEvent',{type:'mousePressed',x:640,y:400,button:'left',buttons:1,clickCount:1})
  await cdp('Input.dispatchKeyEvent',{type:'keyDown',code:'ControlLeft',key:'Control',windowsVirtualKeyCode:17,modifiers:2})
  await menu()
  assert.ok(await evaluate("fixtureInput.some(e=>e.t==='button' && e.down) && fixtureInput.at(-1).t==='release'"))
  await cdp('Input.dispatchMouseEvent',{type:'mouseReleased',x:640,y:400,button:'left',buttons:0,clickCount:1})
  await cdp('Input.dispatchKeyEvent',{type:'keyUp',code:'ControlLeft',key:'Control',windowsVirtualKeyCode:17})
  await checkButtonLayout(evaluate)
  await evaluate("document.querySelector('[data-page=appearance]').click()")
  await select(evaluate,'.viewer-dialog .theme-setting select','light')
  await select(evaluate,'select[name=density]','roomy')
  await evaluate("document.querySelector('.swatches [aria-label=Зелёный]').click()")
  assert.equal(await evaluate('document.documentElement.dataset.accent'),'#008b63')
  await select(evaluate,'select[name=density]','normal')
  assert.equal(await evaluate('document.documentElement.dataset.palette'),'light')
  await escape()
  await singleMenu()
  if(await evaluate('document.fullscreenEnabled')) {
    await menu()
    await cdp('Runtime.evaluate',{expression:"[...document.querySelectorAll('.viewer-dialog button')].find(e=>e.textContent.trim()==='Полноэкранный режим').click()",userGesture:true})
    await until(()=>evaluate("document.fullscreenElement===document.querySelector('.viewer-panel')"))
    assert.equal(await evaluate("document.fullscreenElement.contains(document.querySelector('.viewer-dialog:modal'))"),true)
    await evaluate("document.querySelector('[data-page=keyboard]').click()")
    await until(()=>evaluate("document.fullscreenElement.contains(document.querySelector('.keyboard-panel'))"))
    await evaluate("document.querySelector('.viewer-dialog [data-close]').click()")
    await evaluate("document.exitFullscreen().then(()=>true)")
    await singleMenu()
    console.log('VIEWER_FULLSCREEN_PASS: menu and keyboard inside fullscreen element')
  }
  await menu()
  await evaluate("document.querySelector('.end-session').click()")
  console.log('VIEWER_CONTROL_PASS: themes, 104 keys, persistent NumPad, release, text, local focus, 280–1280 px and rotation')
}
