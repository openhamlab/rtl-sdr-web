/* Test adapter only. Calls the original upstream C files outside this repo.
 * No C implementation is linked into the Rust application. GPL-2.0-or-later. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tuner_e4k.h"
#include "tuner_fc0012.h"
#include "tuner_fc0013.h"
#include "tuner_fc2580.h"
static uint8_t regs[256][256],pointer[256],cal=32;
static unsigned writes[65536][3],count;
static unsigned gpio_pin[32],gpio_value[32],gpio_count;
static uint32_t clock_hz;
uint32_t rtlsdr_get_tuner_clock(void *dev){return clock_hz;}
int rtlsdr_i2c_write_fn(void *dev,uint8_t addr,uint8_t *data,int len){
 pointer[addr]=data[0];for(int i=1;i<len;i++){uint8_t reg=data[0]+i-1;regs[addr][reg]=data[i];writes[count][0]=addr;writes[count][1]=reg;writes[count++][2]=data[i];}return len;
}
int rtlsdr_i2c_read_fn(void *dev,uint8_t addr,uint8_t *data,int len){
 for(int i=0;i<len;i++){uint8_t reg=pointer[addr]+i;data[i]=regs[addr][reg];if(addr==0xc8&&reg==7)data[i]|=1;if(addr==0xac&&reg==0x2f)data[i]=0xc0;if(addr==0xc6&&reg==14)data[i]=cal;}return len;
}
int main(int argc,char **argv){
 if(argc!=6)return 2;int kind=atoi(argv[1]),value=atoi(argv[3]),result=0;clock_hz=strtoul(argv[4],0,10);cal=atoi(argv[5]);
 struct e4k_state e={0};e.i2c_addr=0xc8;e.vco.fosc=clock_hz;
 if(kind==1)result=e4k_init(&e);else if(kind==2)result=fc0012_init(0);else if(kind==3)result=fc0013_init(0);else result=fc2580_Initialize(0);
 if(!strcmp(argv[2],"tune")){
  if(kind==1)result=e4k_tune_freq(&e,(uint32_t)value);
  else if(kind==2){gpio_pin[gpio_count]=6;gpio_value[gpio_count++]=value>300000000;result=fc0012_set_params(0,value,6000000);}
  else if(kind==3)result=fc0013_set_params(0,value,6000000);else result=fc2580_SetRfFreqHz(0,value);
 }else if(!strcmp(argv[2],"gain")){
  if(kind==1){int mix=value>340?12:4;result=e4k_set_lna_gain(&e,(value-mix*10)<300?(value-mix*10):300);if(result!=-22)result=e4k_mixer_gain_set(&e,mix);}
  else if(kind==2)result=fc0012_set_gain(0,value);else if(kind==3)result=fc0013_set_lna_gain(0,value);
 }else if(!strcmp(argv[2],"mode")){
  if(kind==1)result=e4k_enable_manual_gain(&e,value);else if(kind==3)result=fc0013_set_gain_mode(0,value);
 }else if(!strcmp(argv[2],"bw")){
  if(kind==1){result=e4k_if_filter_bw_set(&e,E4K_IF_FILTER_MIX,value);result|=e4k_if_filter_bw_set(&e,E4K_IF_FILTER_RC,value);result|=e4k_if_filter_bw_set(&e,E4K_IF_FILTER_CHAN,value);}
  else if(kind==4)result=fc2580_SetBandwidthMode(0,1);
 }
 printf("{\"result\":%d,\"writes\":[",result<0?-1:0);for(unsigned i=0;i<count;i++)printf("%s[%u,%u,%u]",i?",":"",writes[i][0],writes[i][1],writes[i][2]);printf("],\"gpio\":[");for(unsigned i=0;i<gpio_count;i++)printf("%s[%u,%s]",i?",":"",gpio_pin[i],gpio_value[i]?"true":"false");puts("]}");return 0;
}
