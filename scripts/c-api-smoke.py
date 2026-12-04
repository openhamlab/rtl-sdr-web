#!/usr/bin/env python3
"""Check every upstream public symbol and link/run an actual C consumer."""
import ctypes,os,pathlib,re,subprocess,tempfile
root=pathlib.Path(__file__).resolve().parents[1]
library=root/'target/release/librtlsdr.so'
header=(root/'c-api/include/rtl-sdr.h').read_text()
symbols=re.findall(r'RTLSDR_API[^;]*?\b(rtlsdr_\w+)\s*\(',header,re.S)
lib=ctypes.CDLL(str(library))
missing=[name for name in symbols if not hasattr(lib,name)]
assert not missing,missing
with tempfile.TemporaryDirectory(prefix='rtl-sdr-c-abi-') as directory:
    directory=pathlib.Path(directory)
    (directory/'librtlsdr.so.0').symlink_to(library)
    executable=directory/'consumer'
    subprocess.run(['cc','-Wall','-Wextra','-Werror','-I'+str(root/'c-api/include'),str(root/'c-api/tests/consumer.c'),'-L'+str(library.parent),'-lrtlsdr','-o',str(executable)],check=True)
    subprocess.run([str(executable)],env=dict(os.environ,LD_LIBRARY_PATH=str(directory)),check=True,timeout=10)
print(f'C ABI smoke passed: {len(symbols)} public upstream exports, compiled C consumer linked and ran.')
