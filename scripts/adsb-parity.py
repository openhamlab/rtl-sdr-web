#!/usr/bin/env python3
"""Compare the Rust rtl_adsb decoder with the upstream C code on identical IQ bytes.
Pass a real 2 MS/s 1090 MHz .cu8 capture as the second argument to include it.
Usage: python3 -u scripts/adsb-parity.py [../rtl-sdr-blog] [capture.cu8]
"""
import pathlib,random,subprocess,sys,tempfile
root=pathlib.Path(__file__).resolve().parents[1]
upstream=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else root.parent/'rtl-sdr-blog').resolve()
subprocess.run(['cargo','build','--release','--example','adsb_trace','--locked'],cwd=root,check=True)
trace=root/'target/release/examples/adsb_trace'
with tempfile.TemporaryDirectory(prefix='rtl-adsb-oracle-') as directory:
    directory=pathlib.Path(directory)
    oracle=directory/'oracle'
    subprocess.run(['cc','-std=gnu99','-O2','-w','-I'+str(root/'tests/upstream/include'),'-I'+str(upstream/'include'),'-I'+str(upstream/'src'),str(root/'tests/upstream/adsb_oracle.c'),'-lm','-lpthread','-o',str(oracle)],check=True)
    rng=random.Random(3)
    block=16*16384
    mags=[]
    while len(mags)<block*4//2:
        mags+= [max(0,int(rng.gauss(4,3))) for _ in range(rng.randrange(50,3000))]
        bits=[rng.randrange(2) for _ in range(rng.choice([56,112]))]
        bits[0]=1 if len(bits)==112 else 0
        level=rng.randrange(20,110)
        pre=[level if k in (0,2,7,9) else rng.randrange(0,6) for k in range(16)]
        body=[]
        for b in bits:
            hi,lo=level+rng.randrange(-8,9),rng.randrange(0,12)
            if rng.random()<0.01: hi,lo=lo,hi
            body+= [hi,lo] if b else [lo,hi]
        mags+=pre+body
    iq=bytearray()
    for m in mags[:block*4//2]:
        m=min(m,127)
        iq+=bytes([127+m if rng.random()<0.5 else 127-m, 127+rng.randrange(-2,3)])
    inputs=[directory/'synthetic.cu8']
    inputs[0].write_bytes(bytes(iq))
    if len(sys.argv)>2:
        inputs.append(pathlib.Path(sys.argv[2]))
    cases=0
    for path in inputs:
        for quality in ['0','0.5','1','2']:
            for errors in ['0','5','20']:
                for short in ['0','1']:
                    for verbose in ['0','1']:
                        args=[str(path),quality,errors,short,verbose]
                        c=subprocess.run([str(oracle),*args],capture_output=True,check=True).stdout
                        rust=subprocess.run([str(trace),*args],capture_output=True,check=True).stdout
                        cases+=1
                        if c!=rust:
                            print('Mismatch',path.name,args[1:],len(c),len(rust))
                            raise SystemExit(1)
    print(f'rtl_adsb parity passed: {cases} cases over {len(inputs)} input(s), byte-identical output (quality 0/0.5/1/2, error limits, short frames, verbose).')
