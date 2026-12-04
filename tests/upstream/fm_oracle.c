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
int rtlsdr_cancel_async(rtlsdr_dev_t *d) { return 0; }
int rtlsdr_read_async(rtlsdr_dev_t *d, rtlsdr_read_async_cb_t c, void *x, uint32_t n, uint32_t l) { return 0; }
int rtlsdr_read_sync(rtlsdr_dev_t *d, void *b, int l, int *n) { return 0; }
uint32_t rtlsdr_get_center_freq(rtlsdr_dev_t *d) { return 0; }
uint32_t rtlsdr_get_device_count(void) { return 0; }
int rtlsdr_get_device_usb_strings(uint32_t i, char *m, char *p, char *s) { return 0; }
const char *rtlsdr_get_device_name(uint32_t i) { return ""; }
#define main upstream_main
#include "rtl_fm.c"
#undef main
#include "convenience/convenience.c"
int main(int argc, char **argv)
{
	int i, block, freq = 100000000;
	FILE *in;
	unsigned char *buf;
	dongle_init(&dongle);
	demod_init(&demod);
	output_init(&output);
	controller_init(&controller);
	block = atoi(argv[2]);
	in = fopen(argv[1], "rb");
	for (i = 3; i + 1 < argc; i += 2) {
		char *k = argv[i], *v = argv[i + 1];
		if (!strcmp(k, "-s")) { demod.rate_in = (uint32_t)atofs(v); demod.rate_out = (uint32_t)atofs(v); }
		if (!strcmp(k, "-r")) demod.rate_out2 = (int)atofs(v);
		if (!strcmp(k, "-o")) demod.post_downsample = atoi(v);
		if (!strcmp(k, "-l")) demod.squelch_level = atoi(v);
		if (!strcmp(k, "-F")) { demod.downsample_passes = 1; demod.comp_fir_size = atoi(v); }
		if (!strcmp(k, "-A") && !strcmp(v, "fast")) demod.custom_atan = 1;
		if (!strcmp(k, "-A") && !strcmp(v, "lut")) { atan_lut_init(); demod.custom_atan = 2; }
		if (!strcmp(k, "-M") && !strcmp(v, "am")) demod.mode_demod = &am_demod;
		if (!strcmp(k, "-M") && !strcmp(v, "usb")) demod.mode_demod = &usb_demod;
		if (!strcmp(k, "-M") && !strcmp(v, "lsb")) demod.mode_demod = &lsb_demod;
		if (!strcmp(k, "-M") && !strcmp(v, "raw")) demod.mode_demod = &raw_demod;
		if (!strcmp(k, "-E") && !strcmp(v, "deemp")) demod.deemph = 1;
		if (!strcmp(k, "-E") && !strcmp(v, "dc")) demod.dc_block = 1;
		if (!strcmp(k, "-E") && !strcmp(v, "offset")) dongle.offset_tuning = 1;
		if (!strcmp(k, "-f")) freq = (int)atofs(v);
	}
	demod.rate_in *= demod.post_downsample;
	if (demod.deemph)
		demod.deemph_a = (int)round(1.0/((1.0-exp(-1.0/(demod.rate_out * 75e-6)))));
	optimal_settings(freq, demod.rate_in);
	dongle.mute = BUFFER_DUMP;
	buf = malloc(block);
	while (fread(buf, 1, block, in) == (size_t)block) {
		if (dongle.mute) {
			for (i = 0; i < dongle.mute; i++)
				buf[i] = 127;
			dongle.mute = 0;
		}
		if (!dongle.offset_tuning)
			rotate_90(buf, block);
		for (i = 0; i < block; i++)
			dongle.buf16[i] = (int16_t)buf[i] - 127;
		memcpy(demod.lowpassed, dongle.buf16, 2 * block);
		demod.lp_len = block;
		full_demod(&demod);
		if (demod.squelch_level && demod.squelch_hits > demod.conseq_squelch) {
			demod.squelch_hits = demod.conseq_squelch + 1;
			continue;
		}
		fwrite(demod.result, 2, demod.result_len, stdout);
	}
	return 0;
}
