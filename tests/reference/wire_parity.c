/* Only synthetic public inputs. Binary streams are scoped to this test. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "transform.h"
#include "blake2s.h"
#include "chacha20.h"

static void configure(awg_config_t *cfg, int id, int mode) {
    memset(cfg, 0, sizeof(*cfg));
    cfg->mode = mode;
    cfg->jc = id != 0;
    cfg->jmin = 2; cfg->jmax = 8;
    memset(cfg->server_pub, 0x11, 32);
    memset(cfg->client_pub, 0x22, 32);
    const int pads[][4] = {
        {0,0,0,0}, {7,9,0,0}, {9,20,7,5}, {12,13,16,19},
        {16,16,16,16}, {14,14,14,14}, {1352,1408,1436,256},
    };
    cfg->s1=pads[id][0]; cfg->s2=pads[id][1];
    cfg->s3=pads[id][2]; cfg->s4=pads[id][3];
    cfg->hp_on = id==3 || id==4 || id==6;
    if (cfg->hp_on) memset(cfg->hp_key, 0x33, 32);
    cfg->rt = id==4 || id==5;
    hrange_t *headers[] = {&cfg->h1,&cfg->h2,&cfg->h3,&cfg->h4};
    for (unsigned i=0; i<4; i++) {
        uint32_t first = id ? (i+1)*100 : i+1;
        *headers[i]=(hrange_t){first, first+(id>=2 ? 31 : 0)};
    }
    const char *why;
    if (config_validate(cfg, &why)) exit(2);
    config_compute(cfg);
}

static void write_frame(const uint8_t *bytes, int len) {
    if (!bytes || len<=0 || len>1500) exit(3);
    putchar(len & 255);
    putchar(len >> 8);
    if (fwrite(bytes,1,(size_t)len,stdout)!=(size_t)len) exit(3);
}

static int read_frame(uint8_t *bytes) {
    int lo=getchar(), hi=getchar();
    if (lo==EOF || hi==EOF) exit(4);
    int len=lo+(hi<<8);
    if (len<=0 || len>1500 || fread(bytes,1,(size_t)len,stdin)!=(size_t)len) exit(4);
    return len;
}

static void verify(awg_config_t *receiver, const uint8_t *native, int n, int kind) {
    uint8_t packet[1500];
    int length=read_frame(packet), restored=0;
    if (kind<=2) {
        uint32_t mask=0;
        if (receiver->hp_on) {
            uint8_t block[64];
            if (length<12) exit(5);
            chacha20_block(receiver->hp_key,packet,0,block);
            memcpy(&mask,block,4);
        }
        if (!awg_rt_proved_handshake(receiver,config_active_profile(receiver),
                                     packet,length,mask)) exit(6);
    }
    uint8_t *decoded=transform_inbound(packet,length,receiver,&restored);
    if (!decoded || restored!=n || memcmp(decoded,native,(size_t)n)) exit(7);
}

int main(int argc, char **argv) {
    if (argc!=2) return 1;
    int check=strcmp(argv[1],"verify")==0;
    int kinds[]={1,2,3,4,4,4,4,4};
    int sizes[]={148,92,64,32,64,92,148,1200};
    for (int id=0; id<7; id++) for (int mode=0; mode<2; mode++) {
        awg_config_t sender,receiver;
        configure(&sender,id,mode);
        configure(&receiver,id,1-mode);
        for (int t=0; t<8; t++) {
            uint8_t arena[3000]={0}, *native=arena+1500;
            int n=sizes[t], kind=kinds[t];
            native[0]=(uint8_t)kind;
            for (int b=4; b<n; b++) native[b]=(uint8_t)(b+id*13+mode*19+t*7);
            if (kind==1) recompute_mac1(native,sender.mac1key_out);
            if (kind==2) recompute_mac1_response(native,sender.mac1key_out);
            if (check) {
                verify(&receiver,native,n,kind);
            } else {
                int length=0, prelude=0;
                write_frame(native,n);
                uint64_t seed=0x94d049bb133111ebULL+(uint64_t)(100*id+10*mode+t);
                uint8_t *wire=transform_outbound(arena,1500,n,&sender,seed,&length,&prelude);
                if (prelude!=(kind==1 && id!=0)) return 8;
                write_frame(wire,length);
            }
        }
    }
    if (check && (getchar()!=EOF || ferror(stdin))) return 9;
    return ferror(stdout) ? 10 : 0;
}
