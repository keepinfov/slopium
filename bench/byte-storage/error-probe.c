#ifdef NDEBUG
#error "byte study requires active assertions"
#endif
#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern int64_t error_probe(int64_t, int64_t, int64_t)
    __asm__("sl_fn_6d61696e3a6572726f722d70726f6265");
static struct { void *p; uint64_t size; } ledger[64];
static uint64_t live, blocks, calls, requested, peak;
void *sl_rt_alloc(uint64_t size) {
    assert(size <= SIZE_MAX);
    void *p = malloc((size_t)size); assert(p);
    size_t i = 0; while (i < 64 && ledger[i].p) ++i; assert(i < 64);
    ledger[i].p = p; ledger[i].size = size;
    live += size; ++blocks; ++calls; requested += size;
    if (live > peak) peak = live;
    return p;
}
void sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0; while (i < 64 && ledger[i].p != p) ++i;
    assert(i < 64 && live >= ledger[i].size && blocks > 0);
    live -= ledger[i].size; --blocks; ledger[i].p = NULL; ledger[i].size = 0;
    free(p);
}
_Noreturn void sl_rt_abort(void) { fputs("R3 data abort\n", stderr); exit(101); }
_Noreturn void sl_rt_panic(const char *s) {
    fprintf(stderr, "R3 data panic: %s\n", s); exit(101);
}
int main(void) {
    const uint64_t expected[] = {0, 1, 1, 2, 1, 2, 2};
    puts("mode,allocs,requested_bytes,peak_bytes");
    for (int64_t mode = 0; mode < 7; ++mode) {
        assert(live == 0 && blocks == 0);
        calls = requested = peak = 0;
        assert(error_probe(mode, 4, 123) == 42);
        assert(live == 0 && blocks == 0 && calls == expected[mode]);
        for (size_t i = 0; i < 64; ++i) assert(!ledger[i].p);
        printf("%" PRId64 ",%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n",
               mode, calls, requested, peak);
    }
    const int64_t codes[] = {0, 95};
    const int64_t completed[] = {0, INT64_MAX};
    for (size_t edge = 0; edge < 2; ++edge) {
        for (int64_t mode = 0; mode < 7; ++mode) {
            assert(live == 0 && blocks == 0);
            calls = requested = peak = 0;
            assert(error_probe(mode, codes[edge], completed[edge]) == 42);
            assert(live == 0 && blocks == 0 && calls == expected[mode]);
            for (size_t i = 0; i < 64; ++i) assert(!ledger[i].p);
        }
    }
    fprintf(stderr, "R3 error data: 7 shapes, 21 cases, distinct EOF/no-op, exact raw/progress, zero outstanding allocations ... ok\n");
    return 0;
}
