// Bounded jitter buffer: drop stale audio rather than accumulating latency.
class RadioAudio extends AudioWorkletProcessor {
  constructor() {
    super();this.buffer=new Float32Array(48000);this.read=0;this.write=0;this.count=0;this.started=false;this.ticks=0;
    this.port.onmessage=({data})=>{
      if(data.reset){this.read=0;this.write=0;this.count=0;this.started=false;return;}
      const samples=data.samples;if(!samples)return;
      if(this.count+samples.length>14400){this.read=this.write;this.count=0;this.started=false;}
      for(const value of samples){this.buffer[this.write]=value/32768;this.write=(this.write+1)%this.buffer.length;this.count++;}
      if(this.count>=2400)this.started=true;
    };
  }
  process(_inputs,outputs){
    const output=outputs[0][0];
    for(let i=0;i<output.length;i++){
      if(this.started&&this.count>0){output[i]=this.buffer[this.read];this.read=(this.read+1)%this.buffer.length;this.count--;}
      else{output[i]=0;this.started=false;}
    }
    if(++this.ticks%100===0)this.port.postMessage({buffered:this.count/48});
    return true;
  }
}
registerProcessor('radio-audio',RadioAudio);
