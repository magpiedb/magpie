#define ZSTD_STATIC_LINKING_ONLY
#include "zstd.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dlfcn.h>
typedef union { size_t n; max_align_t align; } Header;
static size_t active, peak;
static void *alloc_fn(void *opaque, size_t n) { (void)opaque; Header *h = malloc(sizeof(Header)+n); assert(h); h->n=n; active+=n; if(active>peak)peak=active; return h+1; }
static void free_fn(void *opaque, void *p) { (void)opaque; if(p){Header *h=(Header*)p-1;active-=h->n;free(h);} }
static void check(size_t n) { if(ZSTD_isError(n)){fprintf(stderr,"%s\n",ZSTD_getErrorName(n));exit(1);} }
int main(void) {
  void *old=dlopen("/opt/homebrew/lib/libzstd.dylib",RTLD_NOW|RTLD_LOCAL);
  const char *(*old_version)(void)=old?dlsym(old,"ZSTD_versionString"):NULL;
  size_t (*old_decode)(void*,size_t,const void*,size_t)=old?dlsym(old,"ZSTD_decompress"):NULL;
  printf("current_zstd=%s old_decoder=%s\n",ZSTD_versionString(),old_version?old_version():"unavailable");
  size_t sizes[]={16384,16385,1048576,1048577,8388608}; int levels[]={3,9,15,18,19};
  printf("input_bytes,level,window_log,frame_window_bytes,dict_id,context_bytes,peak_context_alloc_bytes,roundtrip,old_decode\n");
  for(size_t i=0;i<sizeof(sizes)/sizeof(*sizes);++i)for(size_t j=0;j<sizeof(levels)/sizeof(*levels);++j){
    size_t n=sizes[i];int level=levels[j];
    unsigned char *src=malloc(n),*dst=malloc(ZSTD_compressBound(n)),*out=malloc(n);assert(src&&dst&&out);
    uint64_t rng=7; for(size_t k=0;k<n;++k){rng=rng*6364136223846793005ULL+1442695040888963407ULL;src[k]=(unsigned char)('a'+((rng>>33)%16));}
    peak=0;assert(active==0);
    ZSTD_customMem mem={alloc_fn,free_fn,NULL}; ZSTD_CCtx *ctx=ZSTD_createCCtx_advanced(mem);assert(ctx);
    check(ZSTD_CCtx_setParameter(ctx,ZSTD_c_compressionLevel,level));check(ZSTD_CCtx_loadDictionary(ctx,NULL,0));
    size_t clen=ZSTD_compress2(ctx,dst,ZSTD_compressBound(n),src,n);check(clen);
    ZSTD_frameHeader h;assert(ZSTD_getFrameHeader(&h,dst,clen)==0);
    ZSTD_compressionParameters cp=ZSTD_getCParams(level,n,0);
    size_t dec=ZSTD_decompress(out,n,dst,clen);check(dec);assert(dec==n&&!memcmp(src,out,n));
    int old_ok=-1;if(old_decode){size_t got=old_decode(out,n,dst,clen);old_ok=(got==n&&!memcmp(src,out,n));assert(old_ok);}
    printf("%zu,%d,%u,%llu,%u,%zu,%zu,ok,%d\n",n,level,cp.windowLog,h.windowSize,h.dictID,ZSTD_sizeof_CCtx(ctx),peak,old_ok);
    ZSTD_freeCCtx(ctx);assert(active==0);free(out);free(dst);free(src);
  }
  return 0;
}
