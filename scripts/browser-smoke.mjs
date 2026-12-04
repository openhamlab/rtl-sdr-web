// Optional browser QA. Requires Playwright on the host; no HTTP listener needed.
// Run: node scripts/browser-smoke.mjs
import { chromium } from 'playwright';
import { readFile, mkdir } from 'node:fs/promises';
import assert from 'node:assert/strict';
const root=new URL('../web-server/web/',import.meta.url);
const files=['index.html','style.css','app.js','audio-worklet.js'];
const assets=Object.fromEntries(await Promise.all(files.map(async name=>[name,await readFile(new URL(name,root),'utf8')])));
const browser=await chromium.launch({headless:true});
try{
  const page=await browser.newPage({viewport:{width:1440,height:1000}}),errors=[];
  page.on('pageerror',error=>errors.push(error.message));
  await page.route('http://localhost/**',async route=>{
    const path=new URL(route.request().url()).pathname,file=path==='/'?'index.html':path.slice(1);
    await route.fulfill({status:assets[file]?200:404,contentType:file.endsWith('.js')?'text/javascript':file.endsWith('.css')?'text/css':'text/html',body:assets[file]||'not found'});
  });
  await page.addInitScript(()=>{
    const initial={center_hz:100000000,tune_hz:100000000,sample_rate:1024000,mode:'wbfm',bandwidth:180000,gain:null,ppm:0,bias_tee:false,squelch_db:-100};
    window.__commands=[];
    class FakeSocket extends EventTarget{
      static OPEN=1;
      constructor(){super();this.readyState=1;this.settings={...initial};this.sequence=0;
        setTimeout(()=>this.emit({type:'hello',version:1,source:'SIMULATOR browser fixture',settings:this.settings}),30);
        setInterval(()=>this.emit({type:'frame',sequence:this.sequence++,settings:this.settings,audio_rate:48000,
          spectrum:Array.from({length:2048},(_,i)=>-99+70*Math.exp(-1*((i-1024)/100)**2)),
          audio:Array.from({length:2400},(_,i)=>Math.round(8000*Math.sin(2*Math.PI*1000*i/48000)))}),50);
      }
      emit(data){this.dispatchEvent(new MessageEvent('message',{data:JSON.stringify(data)}));}
      send(json){const command=JSON.parse(json);window.__commands.push(command);this.settings={...command.settings};setTimeout(()=>this.emit({type:'state',id:command.id,settings:this.settings}),8);}
    }
    window.WebSocket=FakeSocket;
  });
  await page.goto('http://localhost/');
  await page.waitForFunction(()=>Number(document.querySelector('#frame-count').textContent)>3);
  const box=await page.locator('#spectrum').boundingBox();
  await page.mouse.click(box.x+box.width*.65,box.y+100);await page.waitForTimeout(250);
  assert.equal(await page.locator('#frequency').inputValue(),'100.153600');
  await page.mouse.move(box.x+box.width*.6,box.y+100);await page.mouse.down();await page.mouse.move(box.x+box.width*.7,box.y+100,{steps:8});await page.mouse.up();await page.waitForTimeout(250);
  assert.equal(await page.locator('#frequency').inputValue(),'100.204800');
  await page.locator('#mode').selectOption('am');await page.waitForTimeout(250);
  assert.equal(await page.locator('#mode').inputValue(),'am');assert.equal(await page.locator('#bandwidth').inputValue(),'12000');
  await page.locator('#mode').selectOption('usb');await page.waitForTimeout(250);
  assert.equal(await page.locator('#bandwidth').inputValue(),'3000');
  await page.locator('#audio').click();await page.waitForTimeout(400);
  assert.equal(await page.locator('#audio').getAttribute('aria-pressed'),'true');
  assert.notEqual(await page.locator('#audio-buffer').textContent(),'Stopped');
  await page.locator('#zoom').selectOption('4');assert.match(await page.locator('#span-label').textContent(),/0\.256/);
  await mkdir(new URL('../test-results/',import.meta.url),{recursive:true});
  await page.screenshot({path:new URL('../test-results/desktop.png',import.meta.url).pathname,fullPage:true});
  await page.setViewportSize({width:390,height:844});await page.waitForTimeout(150);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  await page.screenshot({path:new URL('../test-results/mobile.png',import.meta.url).pathname,fullPage:true});
  assert.deepEqual(errors,[]);console.log('Browser smoke checks passed (mock receiver transport).');
}finally{await browser.close();}
