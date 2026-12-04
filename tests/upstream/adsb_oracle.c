#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rtl-sdr.h"
int rtlsdr_open(rtlsdr_dev_t **d, uint32_t i) { return 0; }
int rtlsdr_close(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_set_bias_tee(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_set_sample_rate(rtlsdr_dev_t *d, uint32_t r) { return 0; }
int rtlsdr_set_center_freq(rtlsdr_dev_t *d, uint32_t f) { return 0; }
int rtlsdr_reset_buffer(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_set_tuner_gain_mode(rtlsdr_dev_t *d, int m) { return 0; }
int rtlsdr_get_tuner_gains(rtlsdr_dev_t *d, int *g) { return 0; }
int rtlsdr_set_tuner_gain(rtlsdr_dev_t *d, int g) { return 0; }
int rtlsdr_set_freq_correction(rtlsdr_dev_t *d, int p) { return 0; }
int rtlsdr_set_direct_sampling(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_set_offset_tuning(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_set_agc_mode(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_cancel_async(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_read_async(rtlsdr_dev_t *d, rtlsdr_read_async_cb_t c, void *x, uint32_t n, uint32_t l) { return 0; }
uint32_t rtlsdr_get_device_count(void) { return 0; }
int rtlsdr_get_device_usb_strings(uint32_t i, char *m, char *p, char *s) { return 0; }
const char *rtlsdr_get_device_name(uint32_t i) { return ""; }
#define main upstream_main
#include "rtl_adsb.c"
#undef main
#include "convenience/convenience.c"
int main(int argc, char **argv)
{
	FILE *in = fopen(argv[1], "rb");
	int len;
	quality = (int)(atof(argv[2]) * 10);
	allowed_errors = atoi(argv[3]);
	short_output = atoi(argv[4]);
	verbose_output = atoi(argv[5]);
	file = stdout;
	squares_precompute();
	buffer = malloc(DEFAULT_BUF_LENGTH);
	while (fread(buffer, 1, DEFAULT_BUF_LENGTH, in) == DEFAULT_BUF_LENGTH) {
		len = magnitute(buffer, DEFAULT_BUF_LENGTH);
		manchester((uint16_t*)buffer, len);
		messages((uint16_t*)buffer, len);
	}
	return 0;
}
