// Bounded jitter buffer: drop stale audio rather than accumulating latency.
const FADE=1/240;
class RadioAudio extends AudioWorkletProcessor {
  constructor() {
    super();this.buffer=new Float32Array(48000);this.read=0;this.write=0;this.count=0;this.started=false;this.ticks=0;
    this.gain=0;this.last=0;this.cut=null;
    this.port.onmessage=({data})=>{
      if(data.reset){this.cut=this.write;return;}
      const samples=data.samples;if(!samples)return;
      if(this.cut===null&&this.count+samples.length>14400)this.cut=this.write;
      for(const value of samples){this.buffer[this.write]=value/32768;this.write=(this.write+1)%this.buffer.length;this.count++;}
      if(this.count>=2400)this.started=true;
    };
  }
  process(_inputs,outputs){
    const output=outputs[0][0],size=this.buffer.length;
    for(let i=0;i<output.length;i++){
      const fading=this.cut!==null,readable=this.count>0&&(fading?this.read!==this.cut:this.started);
      if(readable){this.last=this.buffer[this.read];this.read=(this.read+1)%size;this.count--;}
      else if(!fading)this.started=false;
      const target=readable&&!fading?1:0;
      this.gain=target>this.gain?Math.min(target,this.gain+FADE):Math.max(target,this.gain-FADE);
      output[i]=this.last*this.gain;
      if(fading&&this.gain===0){
        this.count=(this.write-this.cut+size)%size;this.read=this.cut;this.cut=null;this.started=this.count>=2400;
      }
    }
    if(++this.ticks%100===0)this.port.postMessage({buffered:this.count/48});
    return true;
  }
}
registerProcessor('radio-audio',RadioAudio);
