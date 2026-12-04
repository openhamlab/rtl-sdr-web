#!/usr/bin/env python3
"""Compare the Rust rtl_power DSP and CSV output with the upstream C code on identical IQ bytes.
Requires a C compiler only for the test oracle, never for building the application.
Usage: python3 -u scripts/power-parity.py [../rtl-sdr-blog]
"""
import itertools,pathlib,random,subprocess,sys,tempfile,math
root=pathlib.Path(__file__).resolve().parents[1]
upstream=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else root.parent/'rtl-sdr-blog').resolve()
subprocess.run(['cargo','build','--release','--example','power_trace','--locked'],cwd=root,check=True)
trace=root/'target/release/examples/power_trace'
with tempfile.TemporaryDirectory(prefix='rtl-power-oracle-') as directory:
    directory=pathlib.Path(directory)
    oracle=directory/'oracle'
    subprocess.run(['cc','-std=gnu99','-O2','-w','-I'+str(root/'tests/upstream/include'),'-I'+str(upstream/'include'),'-I'+str(upstream/'src'),str(root/'tests/upstream/power_oracle.c'),'-lm','-o',str(oracle)],check=True)
    rng=random.Random(7)
    iq=directory/'iq.bin'
    samples=bytearray()
    for n in range(1<<20):
        phase=2*math.pi*0.123*n
        samples+=bytes([max(0,min(255,int(127.5+40*math.cos(phase)+rng.gauss(0,12)))),max(0,min(255,int(127.5+40*math.sin(phase)+rng.gauss(0,12))))])
    iq.write_bytes(samples)
    ranges=['88M:108M:125k','99M:101M:100k','100M:100.2M:1k','100M:100.5M:10','24M:1.2G:1M','400M:402M:5k','100M:103M:2.5M']
    cases=[]
    for r in ranges:
        for crop in ['0','0.25']:
            for boxcar,fir in [('1','0'),('0','0'),('0','9')]:
                for window in range(8):
                    for peak in ['0','1']:
                        cases.append([r,crop,boxcar,fir,str(window),peak,'3',str(iq)])
    for case in cases:
        c=subprocess.run([str(oracle),*case],capture_output=True,check=True).stdout
        rust=subprocess.run([str(trace),*case],capture_output=True,check=True).stdout
        if c!=rust:
            print('Mismatch',case[:-1])
            for a,b in zip(c.decode().splitlines(),rust.decode().splitlines()):
                if a!=b:
                    print(' C:   ',a[:300]);print(' Rust:',b[:300]);break
            raise SystemExit(1)
    print(f'rtl_power parity passed: {len(cases)} cases, byte-identical CSV rows (ranges, crop, boxcar/FIR downsampling, all windows, peak hold).')
