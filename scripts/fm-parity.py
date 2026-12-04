#!/usr/bin/env python3
"""Compare the Rust rtl_fm demodulator with the upstream C code on identical IQ bytes.
Requires a C compiler only for the test oracle, never for building the application.
Usage: python3 -u scripts/fm-parity.py [../rtl-sdr-blog]
"""
import math,pathlib,random,subprocess,sys,tempfile
root=pathlib.Path(__file__).resolve().parents[1]
upstream=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else root.parent/'rtl-sdr-blog').resolve()
subprocess.run(['cargo','build','--release','--example','fm_trace','--locked'],cwd=root,check=True)
trace=root/'target/release/examples/fm_trace'
with tempfile.TemporaryDirectory(prefix='rtl-fm-oracle-') as directory:
    directory=pathlib.Path(directory)
    oracle=directory/'oracle'
    subprocess.run(['cc','-std=gnu99','-O2','-w','-I'+str(root/'tests/upstream/include'),'-I'+str(upstream/'include'),'-I'+str(upstream/'src'),str(root/'tests/upstream/fm_oracle.c'),'-lm','-lpthread','-o',str(oracle)],check=True)
    rng=random.Random(11)
    iq=directory/'iq.bin'
    samples=bytearray()
    phase=0.0
    for n in range(1<<19):
        phase+=2*math.pi*(0.05+0.03*math.sin(2*math.pi*n/4000))
        level=0 if (n//60000)%3==2 else 50
        samples+=bytes([max(0,min(255,int(127.5+level*math.cos(phase)+rng.gauss(0,6)))),max(0,min(255,int(127.5+level*math.sin(phase)+rng.gauss(0,6))))])
    iq.write_bytes(samples)
    configs=[
        [],['-M','am'],['-M','usb'],['-M','lsb'],['-M','raw'],
        ['-A','fast'],['-A','lut'],['-E','deemp'],['-E','dc'],['-E','offset'],
        ['-s','170k','-r','32k','-A','fast','-E','deemp'],
        ['-s','12k','-o','4'],['-s','48k','-o','2','-E','dc'],
        ['-F','0'],['-F','9'],['-F','9','-s','8k'],['-M','am','-F','9','-s','16k'],
        ['-l','40'],['-l','40','-M','am'],['-s','1000'],['-s','200k','-M','usb','-E','dc'],
    ]
    cases=0
    for config in configs:
        for block in [16384,49152]:
            c=subprocess.run([str(oracle),str(iq),str(block),*config],capture_output=True,check=True).stdout
            rust=subprocess.run([str(trace),str(iq),str(block),*config],capture_output=True,check=True).stdout
            cases+=1
            if c!=rust:
                first=next((i for i,(a,b) in enumerate(zip(c,rust)) if a!=b),min(len(c),len(rust)))
                print('Mismatch',config,block,'C bytes',len(c),'Rust bytes',len(rust),'first difference at byte',first)
                raise SystemExit(1)
    print(f'rtl_fm parity passed: {cases} cases, byte-identical audio (fm/am/usb/lsb/raw, atan std/fast/lut, deemphasis, DC block, resampling, oversampling, CIC+droop FIR, squelch).')
