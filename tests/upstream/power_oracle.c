#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rtl-sdr.h"
static FILE *iq_source;
static uint32_t center;
uint32_t rtlsdr_get_center_freq(rtlsdr_dev_t *d) { return center; }
int rtlsdr_set_center_freq(rtlsdr_dev_t *d, uint32_t f) { center = f; return 0; }
int rtlsdr_read_sync(rtlsdr_dev_t *d, void *buf, int len, int *n_read)
{
	int got = 0;
	while (got < len) {
		size_t r = fread((char *)buf + got, 1, len - got, iq_source);
		if (r == 0) { rewind(iq_source); continue; }
		got += (int)r;
	}
	*n_read = got;
	return 0;
}
int rtlsdr_open(rtlsdr_dev_t **d, uint32_t i) { return 0; }
int rtlsdr_close(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_set_bias_tee(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_set_sample_rate(rtlsdr_dev_t *d, uint32_t r) { return 0; }
int rtlsdr_reset_buffer(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_set_tuner_gain_mode(rtlsdr_dev_t *d, int m) { return 0; }
int rtlsdr_get_tuner_gains(rtlsdr_dev_t *d, int *g) { return 0; }
int rtlsdr_set_tuner_gain(rtlsdr_dev_t *d, int g) { return 0; }
int rtlsdr_set_freq_correction(rtlsdr_dev_t *d, int p) { return 0; }
int rtlsdr_set_direct_sampling(rtlsdr_dev_t *d, int on) { return 0; }
int rtlsdr_set_offset_tuning(rtlsdr_dev_t *d, int on) { return 0; }
uint32_t rtlsdr_get_device_count(void) { return 0; }
int rtlsdr_get_device_usb_strings(uint32_t i, char *m, char *p, char *s) { return 0; }
const char *rtlsdr_get_device_name(uint32_t i) { return ""; }
#define main upstream_main
#define usleep oracle_usleep
#include "rtl_power.c"
#undef main
#undef usleep
int oracle_usleep(__useconds_t x) { return 0; }
#include "convenience/convenience.c"
int main(int argc, char **argv)
{
	int i, p, passes;
	double (*windows[])(int, int) = {rectangle, hamming, blackman, blackman_harris, hann_poisson, youssef, kaiser, bartlett};
	double crop = atof(argv[2]);
	boxcar = atoi(argv[3]);
	comp_fir_size = atoi(argv[4]);
	peak_hold = atoi(argv[6]);
	passes = atoi(argv[7]);
	iq_source = fopen(argv[8], "rb");
	file = stdout;
	freopen("/dev/null", "w", stderr);
	frequency_range(argv[1], crop);
	sine_table(tunes[0].bin_e);
	fft_buf = malloc(tunes[0].buf_len * sizeof(int16_t));
	window_coefs = malloc((1 << tunes[0].bin_e) * sizeof(int));
	for (i = 0; i < (1 << tunes[0].bin_e); i++)
		window_coefs[i] = (int)(256 * windows[atoi(argv[5])](i, 1 << tunes[0].bin_e));
	for (p = 0; p < passes; p++) {
		scanner();
		if (p % 2 == 1 || p == passes - 1)
			for (i = 0; i < tune_count; i++)
				csv_dbm(&tunes[i]);
	}
	return 0;
}
