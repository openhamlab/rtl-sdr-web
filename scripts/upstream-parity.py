#!/usr/bin/env python3
"""Compare Rust tuner writes to the actual upstream C functions with mocked I2C.
Requires a C compiler only for the test oracle, never for building the application.
Usage: python3 -u scripts/upstream-parity.py [../rtl-sdr-blog]
"""
import itertools,json,pathlib,subprocess,sys,tempfile
root=pathlib.Path(__file__).resolve().parents[1]
upstream=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else root.parent/'rtl-sdr-blog').resolve()
trace=root/'target/debug/examples/tuner_trace'
with tempfile.TemporaryDirectory(prefix='rtl-sdr-oracle-') as directory:
    oracle=pathlib.Path(directory)/'oracle'
    subprocess.run(['cc','-std=c99','-O2','-I'+str(upstream/'include'),str(root/'tests/upstream/tuner_oracle.c'),*[str(upstream/'src'/('tuner_'+name+'.c')) for name in ['e4k','fc0012','fc0013','fc2580']],'-o',str(oracle)],check=True)
    cases=[]
    thresholds={1:[72400000,81200000,108300000,140000000,162500000,216600000,325000000,350000000,432000000,667000000,1135000000,1200000000],2:[37084000,55625000,74167000,111250000,148334000,222500000,296667000,300000000,445000000,593334000],3:[37084000,55625000,74167000,111250000,148334000,177500000,184500000,191500000,198500000,205500000,219500000,222500000,296667000,300000000,445000000,593334000,862000000,950000000],4:[400000000,538000000,794000000,1000000000,1300000000]}
    gains={1:[-10,15,40,65,90,115,140,165,190,215,240,290,340,420],2:[-99,-40,71,179,192],3:[-99,-73,-65,-63,-60,-58,-54,58,61,63,65,67,68,70,71,179,181,182,184,186,188,191,197],4:[0]}
    for kind in range(1,5):
        cases += [(kind,'init',0,28800000,32)]
        for hz in sorted({100000000,500000000,*[t+d for t in thresholds[kind] for d in [-1,0,1]]}):
            for cal in ([0,32,63] if kind in [2,3] else [32]):cases.append((kind,'tune',hz,28800000,cal))
        for gain in gains[kind]:cases.append((kind,'gain',gain,28800000,32))
        for bw in [225001,1024000,2400000,3200000,8000000]:cases.append((kind,'bw',bw,28800000,32))
        for mode in [0,1]:cases.append((kind,'mode',mode,28800000,32))
    for case in cases:
        args=list(map(str,case))
        c=json.loads(subprocess.check_output([str(oracle),*args],stderr=subprocess.DEVNULL))
        rust=json.loads(subprocess.check_output([str(trace),*args]))
        if c!=rust:
            print('Mismatch',case)
            for key in ['result','writes','gpio']:
                if c[key]!=rust[key]:
                    print(key, '\n C:',c[key],'\n Rust:',rust[key])
            raise SystemExit(1)
    print(f'Upstream parity passed: {len(cases)} cases, four legacy tuner backends, exact register write traces.')
