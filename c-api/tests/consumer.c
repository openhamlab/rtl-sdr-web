/* C consumer ABI smoke test. This file is not part of the Rust implementation. */
#include <assert.h>
#include <stddef.h>
#include "rtl-sdr.h"
int main(void) {
    rtlsdr_dev_t *dev=NULL;
    assert(rtlsdr_open(NULL,0)<0);
    assert(rtlsdr_close(dev)<0);
    assert(rtlsdr_set_center_freq(dev,100000000)<0);
    assert(rtlsdr_set_sample_rate(dev,2400000)<0);
    assert(rtlsdr_get_tuner_type(dev)==RTLSDR_TUNER_UNKNOWN);
    assert(rtlsdr_get_center_freq(dev)==0);
    assert(rtlsdr_get_sample_rate(dev)==0);
    assert(rtlsdr_set_direct_sampling(dev,2)<0);
    assert(rtlsdr_read_async(dev,NULL,NULL,0,0)<0);
    assert(rtlsdr_cancel_async(dev)<0);
    return 0;
}
