#include <stdint.h>
#include <stdio.h>
extern int thread_selfcounts(int, void*, size_t);
int main(void) {
 for(int i=0; i<6;i++) {
 uint64_t a[2],b[2];
 int j=thread_selfcounts(1,a,16);
 uint64_t n=i<3?1:1000000;
 asm volatile("1: subs %0,%0,#1\nb.ne 1b" : "+r"(n) : : "cc");
 int k=thread_selfcounts(1,b,16);
 printf("%d %d %llu\n",j,k,b[0]-a[0]); }
}
