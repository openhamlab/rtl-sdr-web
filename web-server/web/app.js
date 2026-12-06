'use strict';
const $=id=>document.getElementById(id);
let settings={center_hz:100000000,tune_hz:100000000,sample_rate:1024000,mode:'wbfm',bandwidth:180000,gain:null,ppm:0,bias_tee:false,squelch_db:-100};
let socket,connected=false,source='',requestId=Date.now()*1024+Math.floor(Math.random()*1024),pendingId=0,dirty=false,timer,zoom=1,viewCenter=100000000,frames=0,lastFrame=0;
let spectrumData=new Array(2048).fill(-110),audioContext=null,audioNode=null,audioEnabled=false;
let audioFallbackNext=0;const fallbackPlayers=new Set();
const streamAudio=matchMedia('(pointer:coarse)').matches,stream=new Audio();let liveHls=stream.canPlayType('application/vnd.apple.mpegurl')!=='',streamRetry=0,streamChannel='';
let running=true,runPending=0,dragging=false,presets=[],tuningRestored=false;
const tuningKeys=['tune_hz','sample_rate','mode','bandwidth','gain','squelch_db'];
function saveTuning(value){document.cookie=`rtl-tuning=${encodeURIComponent(JSON.stringify(Object.fromEntries(tuningKeys.map(key=>[key,value[key]]))))}; max-age=31536000; path=/; SameSite=Lax`;}
function savedTuning(){
  try{const cookie=document.cookie.split('; ').find(c=>c.startsWith('rtl-tuning='));return cookie?JSON.parse(decodeURIComponent(cookie.slice(11))):null;}catch{return null;}
}
const plots=['spectrum','ruler','waterfall'].map($);
const history=document.createElement('canvas');
const modeNames={wbfm:'WBFM',fm:'NFM',am:'AM',usb:'USB',lsb:'LSB'};
const bandwidths={wbfm:180000,fm:15000,am:12000,usb:3000,lsb:3000};
const mhz=hz=>(hz/1e6).toFixed(2);
const frequencyText=hz=>(hz/1e6).toFixed(6).replace(/(\.\d\d\d*?)0+$/,'$1');
const tuningSteps={wbfm:10000,fm:6250,am:1000,usb:100,lsb:100};
const snap=hz=>Math.round(hz/tuningSteps[settings.mode])*tuningSteps[settings.mode];
const bandColors={broadcast:'#57dcb5',amateur:'#75bbff',aviation:'#dcbf72',marine:'#5fc7e8',satellite:'#c39bff',utility:'#f69c81'};
const bands=[
  [148.5e3,283.5e3,'LW broadcast','LW','broadcast','am',12000],
  [526.5e3,1705e3,'MW AM broadcast','MW','broadcast','am',12000],
  [1.8e6,2e6,'160 m amateur','160m','amateur','lsb',3000],
  [2.3e6,2.495e6,'120 m shortwave','120m','broadcast','am',6000],
  [3.2e6,3.4e6,'90 m shortwave','90m','broadcast','am',6000],
  [3.5e6,4e6,'80 m amateur','80m','amateur','lsb',3000],
  [3.9e6,4e6,'75 m shortwave','75m','broadcast','am',6000],
  [4.75e6,5.06e6,'60 m shortwave','60m','broadcast','am',6000],
  [5.3515e6,5.3665e6,'60 m amateur','60m','amateur','usb',3000],
  [5.9e6,6.2e6,'49 m shortwave','49m','broadcast','am',6000],
  [7e6,7.3e6,'40 m amateur','40m','amateur','lsb',3000],
  [7.2e6,7.45e6,'41 m shortwave','41m','broadcast','am',6000],
  [9.4e6,9.9e6,'31 m shortwave','31m','broadcast','am',6000],
  [10.1e6,10.15e6,'30 m amateur','30m','amateur','usb',3000],
  [11.6e6,12.1e6,'25 m shortwave','25m','broadcast','am',6000],
  [13.57e6,13.87e6,'22 m shortwave','22m','broadcast','am',6000],
  [14e6,14.35e6,'20 m amateur','20m','amateur','usb',3000],
  [15.1e6,15.8e6,'19 m shortwave','19m','broadcast','am',6000],
  [17.48e6,17.9e6,'16 m shortwave','16m','broadcast','am',6000],
  [18.068e6,18.168e6,'17 m amateur','17m','amateur','usb',3000],
  [18.9e6,19.02e6,'15 m shortwave','15m','broadcast','am',6000],
  [21e6,21.45e6,'15 m amateur','15m','amateur','usb',3000],
  [21.45e6,21.85e6,'13 m shortwave','13m','broadcast','am',6000],
  [24.89e6,24.99e6,'12 m amateur','12m','amateur','usb',3000],
  [25.67e6,26.1e6,'11 m shortwave','11m','broadcast','am',6000],
  [26.965e6,27.405e6,'CB radio','CB','utility','am',12000],
  [28e6,29.7e6,'10 m amateur','10m','amateur','usb',3000],
  [50e6,54e6,'6 m amateur','6m','amateur','usb',3000],
  [87.5e6,108e6,'FM broadcast','FM','broadcast','wbfm',180000],
  [108e6,118e6,'Air navigation (VOR/ILS)','NAV','aviation','am',12000],
  [118e6,137e6,'Airband voice (AM)','Air','aviation','am',12000],
  [137e6,138e6,'Weather satellites (NOAA/Meteor)','WXSat','satellite','fm',40000],
  [144e6,148e6,'2 m amateur','2m','amateur','fm',15000],
  [156e6,162.025e6,'Marine VHF','Marine','marine','fm',15000],
  [162.4e6,162.55e6,'NOAA weather radio','WX','utility','fm',15000],
  [174e6,240e6,'DAB / VHF TV band III','DAB','broadcast'],
  [222e6,225e6,'1.25 m amateur','1.25m','amateur','fm',15000],
  [225e6,400e6,'Military airband','MilAir','aviation','am',12000],
  [420e6,450e6,'70 cm amateur','70cm','amateur','fm',15000],
  [433.05e6,434.79e6,'ISM 433 MHz (LPD, sensors)','ISM433','utility'],
  [446e6,446.2e6,'PMR446','PMR','utility','fm',12000],
  [462.55e6,467.725e6,'FRS / GMRS','FRS','utility','fm',12000],
  [470e6,694e6,'UHF TV','TV','broadcast'],
  [863e6,870e6,'ISM 868 MHz (LoRa, sensors)','ISM868','utility'],
  [902e6,928e6,'ISM 915 MHz (LoRa, sensors)','ISM915','utility'],
  [1087e6,1093e6,'ADS-B / Mode S 1090 MHz','ADS-B','aviation'],
  [1240e6,1300e6,'23 cm amateur','23cm','amateur','fm',15000],
  [1420e6,1421e6,'Hydrogen line (radio astronomy)','H-line','satellite'],
  [1525e6,1559e6,'L-band satellite (Inmarsat)','L-band','satellite'],
  [1574.4e6,1576.4e6,'GPS L1','GPS','satellite'],
  [1616e6,1626.5e6,'Iridium','Iridium','satellite'],
].map(([low,high,name,short,kind,mode,bandwidth])=>({low,high,name,short,kind,mode,bandwidth,lane:0}));
{const ends=[];for(const band of bands){band.lane=ends.findIndex(end=>end<=band.low);if(band.lane<0)band.lane=ends.length;ends[band.lane]=band.high;}}
bands.sort((a,b)=>(b.high-b.low)-(a.high-a.low));
const bandAt=hz=>bands.findLast(band=>hz>=band.low&&hz<=band.high);
function notice(message,kind=''){ $('notice').textContent=message;$('notice').className=kind;$('notice').hidden=connected&&kind!=='error'; }
const maxZoom=32,edgeGrab=6;
function selectBandwidth(){
  const el=$('bandwidth'),text=String(settings.bandwidth);
  let custom=[...el.options].find(o=>o.value==='custom');
  if([...el.options].some(o=>o.value===text)){if(custom)custom.remove();el.value=text;return;}
  if(!custom){custom=new Option('','custom');el.add(custom);}
  custom.textContent=`${settings.bandwidth/1000} kHz`;el.value='custom';
}
function selectValue(id,value){const el=$(id),text=String(value);if(![...el.options].some(o=>o.value===text))el.add(new Option(text,text));el.value=text;}
function syncControls(){
  if(document.activeElement!==$('frequency'))$('frequency').value=frequencyText(settings.tune_hz);
  fitFrequency();
  selectValue('mode',settings.mode);selectBandwidth();selectValue('sample-rate',settings.sample_rate);selectValue('gain',settings.gain===null?'auto':settings.gain);
  $('ppm').value=settings.ppm;$('bias').checked=settings.bias_tee;$('squelch').value=settings.squelch_db;
  $('squelch-value').textContent=settings.squelch_db<=-100?'Off':`${settings.squelch_db} dBFS`;
  $('band-label').textContent=bandAt(settings.tune_hz)?.name||(settings.tune_hz<30e6?'HF band':settings.tune_hz<300e6?'VHF band':'UHF band');
  $('selection-label').textContent=`${modeNames[settings.mode]} · ${settings.bandwidth/1000} kHz`;
  $('session-center').textContent=`${mhz(settings.center_hz)} MHz`;
  clampView();
  $('span-label').textContent=`${(settings.sample_rate/zoom/1e6).toFixed(3)} MHz span`;
  for(const id of ['spectrum','waterfall'])$(id).setAttribute('aria-valuenow',String(settings.tune_hz));
  markCurrentPreset();draw();
}
function setConnected(value){connected=value;$('notice').hidden=value&&$('notice').className!=='error';document.body.classList.toggle('connected',value);$('connection').textContent=value?(running?'Connected':'Stopped'):'Receiver offline';updateRun();}
function updateRun(){
  const button=$('run');button.disabled=!connected||runPending!==0;
  const icon=document.createElement('span');icon.className=running?'run-icon':'run-icon play';button.replaceChildren(icon,running?'Stop receiver':'Start receiver');button.classList.toggle('stopped',!running);button.setAttribute('aria-pressed',String(running));
  if(connected)$('connection').textContent=running?'Connected':'Stopped';
}
function setRunning(value){
  running=value;updateRun();
  if(!running){resetAudio();spectrumData=new Array(2048).fill(-120);draw();notice('Receiver stopped. The USB dongle is closed and idle. Press Start receiver to resume.');}
  else notice(source.includes('SIMULATOR')?'SIMULATOR — synthetic RF and test-tone audio. No antenna signal is being received.':'Live receiver. Click or drag on the spectrum to tune.',source.includes('SIMULATOR')?'demo':'');
}
$('run').addEventListener('click',()=>{
  if(!connected||socket.readyState!==WebSocket.OPEN)return;
  runPending=++requestId;updateRun();
  socket.send(JSON.stringify({type:'set_running',id:runPending,running:!running}));
});
function connect(){
  socket=new WebSocket(`${location.protocol==='https:'?'wss':'ws'}://${location.host}/ws`);
  socket.addEventListener('message',({data})=>{
    let event;try{event=JSON.parse(data);}catch{return;}
    if(event.type==='hello'){
      const before=visibleRange();settings=event.settings;viewCenter=zoom===1?settings.center_hz:viewCenter;remapHistory(before);source=event.source;streamChannel=`${settings.tune_hz}|${settings.center_hz}|${settings.mode}`;pendingId=0;dirty=false;setConnected(true);
      if(event.gains?.length){$('gain').replaceChildren(new Option('Automatic','auto'),...event.gains.map(g=>new Option(`${(g/10).toFixed(1)} dB`,String(g))));}
      $('source').textContent=source.includes('SIMULATOR')?'Synthetic RF · 3 test stations':source;
      $('session-source').textContent=source.includes('SIMULATOR')?'Simulator':'USB receiver';
      notice(source.includes('SIMULATOR')?'SIMULATOR — synthetic RF and test-tone audio. No antenna signal is being received.':'Live receiver. Click or drag on the spectrum to tune.',source.includes('SIMULATOR')?'demo':'');
      runPending=0;running=event.running!==false;setRunning(running);
      resetAudio();syncControls();loadPresets();
      if(!tuningRestored){
        tuningRestored=true;const saved=savedTuning();
        if(saved&&modeNames[saved.mode]&&tuningKeys.every(key=>key in saved)&&tuningKeys.some(key=>saved[key]!==settings[key]))loadPreset(saved);
      }
    }else if(event.type==='presets'){
      presets=event.presets;renderPresets();
    }else if(event.type==='running'){
      if(event.id===runPending)runPending=0;setRunning(event.running);
    }else if(event.type==='state'){
      saveTuning(event.settings);
      const channel=`${event.settings.tune_hz}|${event.settings.center_hz}|${event.settings.mode}`;if(channel!==streamChannel){streamChannel=channel;restartStream();}
      if(event.id&&event.id===pendingId)$('notice').hidden=true;
      if(!dirty&&(!pendingId||event.id===pendingId)){const before=visibleRange();settings=event.settings;pendingId=0;if(zoom===1)viewCenter=settings.center_hz;clampView();remapHistory(before);resetAudio();syncControls();}
    }else if(event.type==='frame'){
      lastFrame=performance.now();$('frame-count').textContent=String(++frames);
      if(dragging&&!pendingId)feedAudio(event.audio,event.audio_rate);
      else if(!pendingId&&!dirty){
        const changed=settings.tune_hz!==event.settings.tune_hz||settings.mode!==event.settings.mode||settings.center_hz!==event.settings.center_hz;
        const before=visibleRange();settings=event.settings;if(zoom===1)viewCenter=settings.center_hz;clampView();remapHistory(before);
        if(changed){resetAudio();syncControls();}
        feedAudio(event.audio,event.audio_rate);
      }
      spectrumData=event.spectrum;draw(event.settings);waterfall(event.settings);
    }else if(event.type==='error'){
      if(event.id&&event.id===runPending){runPending=0;updateRun();}
      pendingId=0;dirty=false;notice(event.message,'error');resetAudio();
    }else if(event.type==='status'){
      setConnected(event.connected);if(!event.connected){notice(event.message);pendingId=0;dirty=false;resetAudio();}
    }
  });
  socket.addEventListener('close',()=>{setConnected(false);notice('Web connection lost. Reconnecting…');resetAudio();setTimeout(connect,1200);});
  socket.addEventListener('error',()=>socket.close());
}
function sendSettings(){
  clearTimeout(timer);timer=0;
  dirty=false;
  if(!connected||socket.readyState!==WebSocket.OPEN){notice('Receiver is offline. Start rtl-sdr serve, then reconnect.','error');return;}
  pendingId=++requestId;
  socket.send(JSON.stringify({type:'configure',id:pendingId,settings}));
}
function queueSettings(){dirty=true;if(!dragging&&!timer)timer=setTimeout(sendSettings,75);syncControls();}
function channelMargins(){return settings.mode==='usb'?[0,settings.bandwidth]:settings.mode==='lsb'?[settings.bandwidth,0]:[settings.bandwidth/2,settings.bandwidth/2];}
function tune(hz){
  hz=Math.max(1,Math.min(2200000000,Math.round(hz)));
  applyBandMode(hz);
  const before=visibleRange(),[left,right]=channelMargins(),half=settings.sample_rate/2;
  if(hz-left<settings.center_hz-half||hz+right>settings.center_hz+half){settings.center_hz=hz;viewCenter=hz;}
  settings.tune_hz=hz;if(zoom>1&&Math.abs(hz-viewCenter)>settings.sample_rate/zoom/2)viewCenter=hz;
  clampView();remapHistory(before);queueSettings();
}
function applyBandMode(hz){
  const band=bandAt(hz);
  if(!$('auto-mode').checked||!band?.mode||band===bandAt(settings.tune_hz))return;
  settings.mode=band.mode;settings.bandwidth=Math.min(band.bandwidth,maxBandwidth());
}
function keepChannelInBand(){
  const [left,right]=channelMargins(),half=settings.sample_rate/2;
  settings.tune_hz=Math.round(Math.max(settings.center_hz-half+left,Math.min(settings.center_hz+half-right,settings.tune_hz)));
}
function maxBandwidth(){return Math.min(200000,Math.floor(settings.sample_rate/2));}
function setBandwidth(hz){
  settings.bandwidth=Math.max(1000,Math.min(maxBandwidth(),Math.round(hz/100)*100));
  keepChannelInBand();queueSettings();
}
function formatFrequency(){
  const input=$('frequency'),value=Number(input.value);
  if(input.value===''||!Number.isFinite(value))return;
  input.value=value.toFixed(Math.min(6,Math.max(2,input.value.split('.')[1]?.length||0)));fitFrequency();
}
$('frequency').addEventListener('blur',formatFrequency);
$('tuning-form').addEventListener('submit',event=>{event.preventDefault();formatFrequency();const hz=Number($('frequency').value)*1e6;if(Number.isFinite(hz))tune(hz);});
$('auto-mode').checked=localStorage.getItem('rtl-auto-mode')!=='off';
$('auto-mode').addEventListener('change',()=>localStorage.setItem('rtl-auto-mode',$('auto-mode').checked?'on':'off'));
$('mode').addEventListener('change',()=>{settings.mode=$('mode').value;settings.bandwidth=bandwidths[settings.mode];queueSettings();});
$('bandwidth').addEventListener('change',()=>{if($('bandwidth').value!=='custom')setBandwidth(Number($('bandwidth').value));});
$('sample-rate').addEventListener('change',()=>{const before=visibleRange();settings.sample_rate=Number($('sample-rate').value);settings.bandwidth=Math.min(settings.bandwidth,maxBandwidth());settings.center_hz=settings.tune_hz;viewCenter=settings.center_hz;clampView();remapHistory(before);queueSettings();});
$('gain').addEventListener('change',()=>{settings.gain=$('gain').value==='auto'?null:Number($('gain').value);queueSettings();});
$('ppm').addEventListener('change',()=>{const value=Number($('ppm').value);if(Number.isInteger(value)&&value>=-200&&value<=200){settings.ppm=value;queueSettings();}else notice('PPM must be an integer between -200 and 200.','error');});
$('bias').addEventListener('change',()=>{settings.bias_tee=$('bias').checked;queueSettings();});
$('squelch').addEventListener('input',()=>{settings.squelch_db=Number($('squelch').value);queueSettings();});
function clampView(){
  const half=settings.sample_rate/2,view=settings.sample_rate/zoom/2;
  viewCenter=Math.max(settings.center_hz-half+view,Math.min(settings.center_hz+half-view,viewCenter));
}
function setView(center,value){
  const before=visibleRange();
  zoom=Math.max(1,Math.min(maxZoom,value));viewCenter=center;clampView();remapHistory(before);syncControls();
}

function visibleRange(){const span=settings.sample_rate/zoom;return [viewCenter-span/2,span];}
function frequencyAt(canvas,event){const rect=canvas.getBoundingClientRect(),[low,span]=visibleRange();return low+(event.clientX-rect.left)/rect.width*span;}
function hitTest(canvas,event){
  const rect=canvas.getBoundingClientRect(),[low,span]=visibleRange(),[left,right]=channelMargins();
  const x=event.clientX-rect.left,px=hz=>(hz-low)/span*rect.width;
  const x1=px(settings.tune_hz-left),x2=px(settings.tune_hz+right),wide=x2-x1>=edgeGrab*3;
  const nearLeft=wide?Math.abs(x-x1)<=edgeGrab:x<x1&&x>=x1-edgeGrab;
  const nearRight=wide?Math.abs(x-x2)<=edgeGrab:x>x2&&x<=x2+edgeGrab;
  if(settings.mode!=='usb'&&nearLeft)return 'left';
  if(settings.mode!=='lsb'&&nearRight)return 'right';
  if(x>=x1-edgeGrab&&x<=x2+edgeGrab)return 'channel';
  return 'background';
}
const cursors={left:'ew-resize',right:'ew-resize',channel:'grab',background:'crosshair'};
function panTo(center){
  const view=settings.sample_rate/zoom/2,half=settings.sample_rate/2,[left,right]=channelMargins();
  center=Math.max(1+view,settings.tune_hz+right-2*half+view,Math.min(2200000000-view,settings.tune_hz-left+2*half-view,center));
  const before=visibleRange();
  if(center-view<settings.center_hz-half||center+view>settings.center_hz+half){
    settings.center_hz=Math.round(center-view<settings.center_hz-half?center-view+half:center+view-half);
    keepChannelInBand();queueSettings();
  }
  viewCenter=center;clampView();remapHistory(before);syncControls();
}
{
  const canvas=$('waterfall');let start=null;
  canvas.addEventListener('pointerdown',event=>{if(event.button===0)start=event.clientX;});
  canvas.addEventListener('pointerup',event=>{if(start!==null&&Math.abs(event.clientX-start)<=3)tune(snap(frequencyAt(canvas,event)));start=null;});
  canvas.addEventListener('pointercancel',()=>{start=null;});
}
for(const canvas of [$('spectrum'),$('waterfall')]){
  canvas.addEventListener('keydown',event=>{
    if(!['ArrowLeft','ArrowRight'].includes(event.key))return;
    event.preventDefault();const step=tuningSteps[settings.mode]*(event.shiftKey?10:1);tune(snap(settings.tune_hz)+(event.key==='ArrowRight'?step:-step));
  });
}
{
  const canvas=$('spectrum');
  canvas.addEventListener('wheel',event=>{
    event.preventDefault();
    const rect=canvas.getBoundingClientRect(),fraction=(event.clientX-rect.left)/rect.width,anchor=frequencyAt(canvas,event);
    const amount=Math.max(-150,Math.min(150,event.deltaMode===1?event.deltaY*40:event.deltaY));
    const next=Math.max(1,Math.min(maxZoom,zoom*Math.exp(-amount*0.0015)));
    setView(anchor-(fraction-0.5)*settings.sample_rate/next,next);
  },{passive:false});
  canvas.addEventListener('keydown',event=>{
    if(event.key==='+'||event.key==='='){event.preventDefault();setView(settings.tune_hz,zoom*1.5);}
    else if(event.key==='-'||event.key==='_'){event.preventDefault();setView(viewCenter,zoom/1.5);}
  });
}
{
  const canvas=$('spectrum'),pointers=new Map();let drag=null,pinch=null;
  const spread=()=>{const [a,b]=[...pointers.values()];return {distance:Math.max(20,Math.hypot(a.x-b.x,a.y-b.y)),x:(a.x+b.x)/2};};
  canvas.addEventListener('pointerdown',event=>{
    if(event.button!==0)return;canvas.setPointerCapture(event.pointerId);
    pointers.set(event.pointerId,{x:event.clientX,y:event.clientY});
    if(pointers.size>1){
      if(drag){drag=null;dragging=false;if(dirty)sendSettings();}
      if(pointers.size===2){const {distance,x}=spread();pinch={distance,zoom,anchor:frequencyAt(canvas,{clientX:x})};}
      return;
    }
    dragging=true;
    const kind=event.shiftKey?'hardware':hitTest(canvas,event);
    drag={kind,x:event.clientX,moved:false,width:canvas.getBoundingClientRect().width,span:settings.sample_rate/zoom,view:viewCenter,center:settings.center_hz,tune:settings.tune_hz};
    canvas.style.cursor=kind==='channel'?'grabbing':kind==='background'?'grabbing':cursors[kind]||'grabbing';
  });
  canvas.addEventListener('pointermove',event=>{
    if(pointers.has(event.pointerId))pointers.set(event.pointerId,{x:event.clientX,y:event.clientY});
    if(pinch){
      if(pointers.size!==2)return;
      const {distance,x}=spread(),rect=canvas.getBoundingClientRect(),fraction=(x-rect.left)/rect.width;
      const next=Math.max(1,Math.min(maxZoom,pinch.zoom*distance/pinch.distance));
      setView(pinch.anchor-(fraction-0.5)*settings.sample_rate/next,next);return;
    }
    if(!drag){canvas.style.cursor=event.shiftKey?'grab':cursors[hitTest(canvas,event)];return;}
    if(Math.abs(event.clientX-drag.x)>3)drag.moved=true;
    if(!drag.moved)return;
    const delta=(event.clientX-drag.x)/drag.width*drag.span;
    if(drag.kind==='channel')tune(snap(drag.tune+delta));
    else if(drag.kind==='left')setBandwidth(settings.mode==='lsb'?settings.tune_hz-frequencyAt(canvas,event):2*Math.abs(settings.tune_hz-frequencyAt(canvas,event)));
    else if(drag.kind==='right')setBandwidth(settings.mode==='usb'?frequencyAt(canvas,event)-settings.tune_hz:2*Math.abs(frequencyAt(canvas,event)-settings.tune_hz));
    else if(drag.kind==='background')panTo(drag.view-delta);
    else{const before=visibleRange();settings.center_hz=Math.max(1,Math.min(2200000000,Math.round(drag.center-delta)));settings.tune_hz=Math.max(1,Math.min(2200000000,snap(drag.tune-delta)));viewCenter=zoom===1?settings.center_hz:drag.view-delta;clampView();remapHistory(before);queueSettings();}
  });
  const release=event=>{
    pointers.delete(event.pointerId);
    if(pinch){if(!pointers.size)pinch=null;return;}
    if(!drag)return;
    dragging=false;
    if(!drag.moved&&drag.kind!=='left'&&drag.kind!=='right'&&drag.kind!=='channel')tune(snap(frequencyAt(canvas,event)));
    drag=null;canvas.style.cursor=cursors[hitTest(canvas,event)];if(dirty)sendSettings();
  };
  canvas.addEventListener('pointerup',release);canvas.addEventListener('pointercancel',release);
}

function resize(){
  for(const canvas of plots){const rect=canvas.getBoundingClientRect(),scale=devicePixelRatio||1;canvas.width=Math.max(1,Math.round(rect.width*scale));canvas.height=Math.round(rect.height*scale);}
  history.width=$('waterfall').width;history.height=$('waterfall').height;clearHistory();draw();
}
function clearHistory(){const context=history.getContext('2d');context.fillStyle='#080c15';context.fillRect(0,0,history.width,history.height);$('waterfall').getContext('2d').drawImage(history,0,0);}
const historyCopy=document.createElement('canvas');
function remapHistory([oldLow,oldSpan]){
  const [low,span]=visibleRange(),w=history.width,h=history.height;
  if(!w||!h||(Math.abs(oldLow-low)<1e-3&&Math.abs(oldSpan-span)<1e-3))return;
  historyCopy.width=w;historyCopy.height=h;historyCopy.getContext('2d').drawImage(history,0,0);
  const context=history.getContext('2d');context.fillStyle='#080c15';context.fillRect(0,0,w,h);
  context.imageSmoothingEnabled=false;
  context.drawImage(historyCopy,(oldLow-low)/span*w,0,w*oldSpan/span,h);
  const display=$('waterfall').getContext('2d');display.drawImage(history,0,0);selection(display,w,h);
}
function selection(context,width,height){
  const [low,span]=visibleRange(),[left,right]=channelMargins();const x=(settings.tune_hz-low)/span*width;
  context.fillStyle='#57dcb51c';context.fillRect((settings.tune_hz-left-low)/span*width,0,(left+right)/span*width,height);
  context.strokeStyle='#74edca';context.lineWidth=1.2*(devicePixelRatio||1);context.beginPath();context.moveTo(x,0);context.lineTo(x,height);context.stroke();
}
function sampleAt(x,width,sourceSettings){
  const [low,span]=visibleRange();const hz=low+x/width*span;const position=(hz-sourceSettings.center_hz+sourceSettings.sample_rate/2)/sourceSettings.sample_rate*spectrumData.length-0.5;
  const index=Math.floor(position),fraction=position-index;
  if(index<-1||index>=spectrumData.length)return -120;
  const a=spectrumData[Math.max(0,index)],b=spectrumData[Math.min(spectrumData.length-1,index+1)];
  return a+(b-a)*fraction;
}
function draw(sourceSettings=settings){
  const canvas=$('spectrum'),context=canvas.getContext('2d'),width=canvas.width,height=canvas.height,scale=devicePixelRatio||1;
  context.clearRect(0,0,width,height);context.fillStyle='#0b141e';context.fillRect(0,0,width,height);
  context.font=`${10*scale}px ui-monospace,monospace`;context.textBaseline='middle';
  for(let db=-20;db>=-100;db-=20){const y=(6-db)/116*height;context.strokeStyle='#1c2b39';context.lineWidth=scale;context.beginPath();context.moveTo(0,y);context.lineTo(width,y);context.stroke();context.fillStyle='#668095';context.fillText(String(db),12*scale,y-7*scale);}
  for(let x=width/8;x<width;x+=width/8){context.strokeStyle='#162533';context.beginPath();context.moveTo(x,0);context.lineTo(x,height);context.stroke();}
  const gradient=context.createLinearGradient(0,0,0,height);gradient.addColorStop(0,'#53dfbb50');gradient.addColorStop(1,'#53dfbb02');
  context.beginPath();context.moveTo(0,height);
  for(let x=0;x<width;x+=scale){const db=sampleAt(x,width,sourceSettings);context.lineTo(x,(6-db)/116*height);}
  context.lineTo(width,height);context.closePath();context.fillStyle=gradient;context.fill();
  context.beginPath();for(let x=0;x<width;x+=scale){const y=(6-sampleAt(x,width,sourceSettings))/116*height;if(x===0)context.moveTo(x,y);else context.lineTo(x,y);}
  context.strokeStyle='#66deb8';context.lineWidth=1.1*scale;context.stroke();selection(context,width,height);
  const [low,span]=visibleRange(),labelX=(settings.tune_hz-low)/span*100;
  $('selection-label').style.left=`${Math.max(4,Math.min(80,labelX))}%`;
  const ruler=$('ruler'),r=ruler.getContext('2d');r.fillStyle='#111c27';r.fillRect(0,0,ruler.width,ruler.height);r.font=`${10*scale}px ui-monospace,monospace`;r.fillStyle='#91a7b9';r.textAlign='center';
  const raw=span/7,power=10**Math.floor(Math.log10(raw)),step=[1,2,5,10].map(v=>v*power).find(v=>v>=raw);
  for(let hz=Math.ceil(low/step)*step;hz<=low+span;hz+=step){const x=(hz-low)/span*ruler.width;r.strokeStyle='#3b5265';r.beginPath();r.moveTo(x,0);r.lineTo(x,6*scale);r.stroke();r.fillText((hz/1e6).toFixed(span<200000?4:3),x,20*scale);}
  drawBands(r,ruler.width,low,span,scale);
}
function drawBands(r,width,low,span,scale){
  const high=low+span,visible=bands.filter(band=>band.high>=low&&band.low<=high),stacked=new Set(visible.map(band=>band.lane)).size>1;
  r.textBaseline='middle';r.font=`${10*scale}px ui-sans-serif,system-ui,sans-serif`;
  for(const band of visible){
    const height=(stacked?13:16)*scale,top=(stacked?28+band.lane*15:35)*scale;
    const x0=Math.max(0,(band.low-low)/span*width),x1=Math.min(width,(band.high-low)/span*width),color=bandColors[band.kind];
    r.fillStyle=`${color}26`;r.fillRect(x0,top,x1-x0,height);
    r.fillStyle=color;
    if(band.low>=low)r.fillRect(x0,top,scale,height);
    if(band.high<=high)r.fillRect(x1-scale,top,scale,height);
    const label=[band.name,band.short].find(text=>r.measureText(text).width+8*scale<=x1-x0);
    if(label)r.fillText(label,(x0+x1)/2,top+height/2);
  }
  r.textBaseline='alphabetic';
}
function palette(db){
  const t=Math.max(0,Math.min(1,(db+100)/80));
  const stops=[[0,[8,13,26]],[.25,[17,36,71]],[.5,[27,101,139]],[.72,[58,192,175]],[.9,[226,210,106]],[1,[255,246,208]]];
  for(let i=1;i<stops.length;i++)if(t<=stops[i][0]){const a=stops[i-1],b=stops[i],u=(t-a[0])/(b[0]-a[0]);return a[1].map((v,k)=>Math.round(v+(b[1][k]-v)*u));}return stops.at(-1)[1];
}
function waterfall(sourceSettings){
  const context=history.getContext('2d'),w=history.width,h=history.height,rowHeight=Math.max(1,Math.round(2*(devicePixelRatio||1)));
  context.drawImage(history,0,0,w,h-rowHeight,0,rowHeight,w,h-rowHeight);
  const row=context.createImageData(w,rowHeight);
  for(let x=0;x<w;x++){const rgb=palette(sampleAt(x,w,sourceSettings));for(let y=0;y<rowHeight;y++){const p=(y*w+x)*4;row.data[p]=rgb[0];row.data[p+1]=rgb[1];row.data[p+2]=rgb[2];row.data[p+3]=255;}}
  context.putImageData(row,0,0);
  const display=$('waterfall').getContext('2d');display.drawImage(history,0,0);selection(display,w,h);
}

function resetAudio(){if(audioNode)audioNode.port.postMessage({reset:true});for(const player of fallbackPlayers){try{player.stop();}catch{}}fallbackPlayers.clear();audioFallbackNext=audioContext?.currentTime||0;}
function showAudio(on){$('audio').textContent=on?'Ⅱ Stop audio':'◖ Start audio';$('audio').setAttribute('aria-pressed',String(on));if(!on)$('audio-buffer').textContent='Stopped';}
function startStream(retune=false){
  clearTimeout(streamRetry);stream.src=liveHls?`/live.m3u8?t=${Date.now()}`:`/audio.mp3?t=${Date.now()}${retune?'&retune':''}`;$('audio-buffer').textContent='Connecting…';
  return stream.play();
}
function restartStream(){
  if(!streamAudio||!audioEnabled)return;
  stream.pause();clearTimeout(streamRetry);$('audio-buffer').textContent='Retuning…';
  streamRetry=setTimeout(()=>{if(audioEnabled)startStream(true).catch(()=>{});},liveHls?1200:0);
}
function stopStream(){clearTimeout(streamRetry);stream.pause();stream.removeAttribute('src');stream.load();}
stream.addEventListener('playing',()=>{if(audioEnabled)$('audio-buffer').textContent='Live stream';});
for(const type of ['error','ended','stalled'])stream.addEventListener(type,()=>{
  if(!audioEnabled||!stream.getAttribute('src')||(type==='stalled'&&liveHls))return;
  $('audio-buffer').textContent='Reconnecting…';clearTimeout(streamRetry);streamRetry=setTimeout(()=>{if(audioEnabled)startStream().catch(()=>{});},1500);
});
async function toggleAudio(){
  if(audioEnabled){
    audioEnabled=false;showAudio(false);
    if(streamAudio)stopStream();
    else if(audioContext)await audioContext.suspend();
    return;
  }
  if(streamAudio){
    try{
      audioEnabled=true;showAudio(true);
      try{await startStream();}catch(error){if(!liveHls)throw error;liveHls=false;await startStream();}
    }catch(error){audioEnabled=false;showAudio(false);stopStream();notice(`Audio could not start: ${error.message}`,'error');}
    return;
  }
  try{
    if(!audioContext){
      audioContext=new AudioContext({sampleRate:48000,latencyHint:'interactive'});
      if(audioContext.audioWorklet){
        try{
          await audioContext.audioWorklet.addModule('/audio-worklet.js');
          audioNode=new AudioWorkletNode(audioContext,'radio-audio');audioNode.connect(audioContext.destination);
          audioNode.port.onmessage=({data})=>{$('audio-buffer').textContent=`${Math.round(data.buffered)} ms`;};
        }catch{audioNode=null;}
      }
      audioContext.addEventListener('statechange',resumeAudio);
    }
    await audioContext.resume();resetAudio();audioEnabled=true;showAudio(true);
  }catch(error){notice(`Audio could not start: ${error.message}`,'error');}
}
function resumeAudio(){
  if(audioEnabled&&!streamAudio&&audioContext&&audioContext.state!=='running'&&!document.hidden)audioContext.resume().then(resetAudio).catch(()=>{});
}
document.addEventListener('visibilitychange',resumeAudio);
function feedAudio(samples,rate){
  if(!audioEnabled||streamAudio||!samples?.length)return;
  if(audioNode){audioNode.port.postMessage({samples});return;}
  // AudioWorklet requires a secure context. BufferSource supports plain HTTP LAN clients.
  const now=audioContext.currentTime;if(audioFallbackNext<now||audioFallbackNext>now+.3)audioFallbackNext=now+.06;
  const buffer=audioContext.createBuffer(1,samples.length,rate),data=buffer.getChannelData(0);
  for(let i=0;i<samples.length;i++)data[i]=samples[i]/32768;
  const player=audioContext.createBufferSource();player.buffer=buffer;player.connect(audioContext.destination);fallbackPlayers.add(player);player.onended=()=>fallbackPlayers.delete(player);player.start(audioFallbackNext);audioFallbackNext+=buffer.duration;
  $('audio-buffer').textContent=`${Math.round((audioFallbackNext-now)*1000)} ms`;
}
const presetName=()=>`${modeNames[settings.mode]} ${frequencyText(settings.tune_hz)} MHz`;
const isCurrent=p=>p.tune_hz===settings.tune_hz&&p.mode===settings.mode&&p.bandwidth===settings.bandwidth;
function renderPresets(){
  const modes=[...$('mode').options].map(option=>option.value);
  presets.sort((a,b)=>modes.indexOf(a.mode)-modes.indexOf(b.mode)||b.tune_hz-a.tune_hz||a.name.localeCompare(b.name));
  $('preset-list').replaceChildren(...presets.flatMap((preset,i)=>{
    const rows=[];
    if(i===0||presets[i-1].mode!==preset.mode){
      const heading=document.createElement('li');heading.className='preset-group';heading.textContent=$('mode').querySelector(`option[value="${preset.mode}"]`)?.textContent||modeNames[preset.mode];rows.push(heading);
    }
    const item=document.createElement('li'),load=document.createElement('button'),name=document.createElement('span'),meta=document.createElement('small'),remove=document.createElement('button'),edit=document.createElement('button'),actions=document.createElement('div');
    name.textContent=preset.name;
    meta.textContent=`${frequencyText(preset.tune_hz)} MHz · ${preset.gain===null?'AGC':`${(preset.gain/10).toFixed(1)} dB`}`;
    load.type='button';load.className='preset-load';load.append(name,meta);load.addEventListener('click',()=>loadPreset(preset));
    remove.type='button';remove.className='preset-delete';remove.textContent='×';remove.setAttribute('aria-label',`Delete ${preset.name}`);remove.addEventListener('click',()=>deletePreset(preset));
    edit.type='button';edit.className='preset-edit';edit.textContent='✎';edit.title='Rename';edit.setAttribute('aria-label',`Rename ${preset.name}`);edit.addEventListener('click',()=>editPreset(preset));
    actions.className='preset-actions';actions.append(remove,edit);item.append(load,actions);rows.push(item);return rows;
  }));
  const groups=[];
  presets.forEach((preset,i)=>{
    if(i===0||presets[i-1].mode!==preset.mode){const group=document.createElement('optgroup');group.label=$('mode').querySelector(`option[value="${preset.mode}"]`)?.textContent||modeNames[preset.mode];groups.push(group);}
    groups.at(-1).append(new Option(`${preset.name} · ${frequencyText(preset.tune_hz)} MHz`,String(i)));
  });
  $('preset-select').replaceChildren(new Option(presets.length?'Saved channels':'No saved channels',''),...groups);
  $('preset-select').disabled=!presets.length;
  $('preset-empty').hidden=presets.length>0;markCurrentPreset();
}
function markCurrentPreset(){
  $('preset-name').placeholder=presetName();
  $('preset-list').querySelectorAll('.preset-load').forEach((button,i)=>button.setAttribute('aria-current',String(!!presets[i]&&isCurrent(presets[i]))));
  const current=presets.findIndex(isCurrent);$('preset-select').value=current<0?'':String(current);
}
async function presetRequest(url,options){
  try{
    const response=await fetch(url,options);
    if(!response.ok){notice(await response.text()||'Saved channels request failed.','error');return;}
    presets=await response.json();renderPresets();return true;
  }catch{notice('Could not reach the web server for saved channels.','error');}
}
function loadPresets(){return presetRequest('/presets');}
function loadPreset(preset){
  const before=visibleRange();
  Object.assign(settings,{tune_hz:preset.tune_hz,center_hz:preset.tune_hz,sample_rate:preset.sample_rate,mode:preset.mode,bandwidth:preset.bandwidth,gain:preset.gain,squelch_db:preset.squelch_db});
  viewCenter=settings.center_hz;clampView();remapHistory(before);queueSettings();
}
function editPreset(preset){
  const name=prompt('Rename saved channel',preset.name)?.trim();
  if(!name||name===preset.name)return;
  presetRequest(`/presets/${encodeURIComponent(preset.name)}`,{method:'PUT',headers:{'Content-Type':'application/json'},body:JSON.stringify({...preset,name})});
}
function deletePreset(preset){
  if(confirm(`Delete saved channel "${preset.name}"?`))presetRequest(`/presets/${encodeURIComponent(preset.name)}`,{method:'DELETE'});
}
$('preset-select').addEventListener('change',()=>{const preset=presets[Number($('preset-select').value)];if($('preset-select').value!==''&&preset)loadPreset(preset);});
$('preset-form').addEventListener('submit',async event=>{
  event.preventDefault();
  const typed=$('preset-name').value.trim(),{tune_hz,sample_rate,mode,bandwidth,gain,squelch_db}=settings,channel={tune_hz,sample_rate,mode,bandwidth,gain,squelch_db};
  let name=typed||presetName();
  if(typed){
    if(presets.some(p=>p.name===name)&&!confirm(`Replace saved channel "${name}" with the current settings?`))return;
  }else{
    const saved=presets.findIndex(p=>Object.keys(channel).every(key=>p[key]===channel[key]));
    if(saved>=0){$('preset-list').querySelectorAll('.preset-load')[saved].focus();return;}
    for(let i=2;presets.some(p=>p.name===name);i++)name=`${presetName()} (${i})`;
  }
  if(await presetRequest('/presets',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({name,...channel})}))$('preset-name').value='';
});
$('audio').addEventListener('click',toggleAudio);
function fitFrequency(){
  const input=$('frequency'),[whole,fraction]=input.value.split('.');
  if(fraction?.length>6)input.value=`${whole}.${fraction.slice(0,6)}`;
  $('frequency-ghost').textContent=`${'8'.repeat(Math.max(4,whole.length))}.${'8'.repeat(Math.min(6,Math.max(2,fraction?.length||0)))}`;
}
$('frequency').addEventListener('input',fitFrequency);
new ResizeObserver(resize).observe($('spectrum'));
setInterval(()=>{if(connected&&running&&lastFrame&&performance.now()-lastFrame>4000)notice('Receiver connected, waiting for samples…');},2000);
syncControls();loadPresets();connect();
