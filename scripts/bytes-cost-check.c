#ifdef NDEBUG
#error "byte API costs require assertions"
#endif
#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct SlString { uint64_t len, cap; char *ptr; } SlString;
SlString *sl_rt_string_new(const char *, uint64_t);
extern int64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
static struct { void *p; uint64_t size; } ledger[64];
static uint64_t live, blocks, calls, requested, start_calls, start_bytes;
static uint64_t cold_calls, warm_calls, warm_bytes;
static int phase = -1;
void *sl_rt_alloc(uint64_t size) {
    assert(size <= SIZE_MAX);
    void *p = malloc((size_t)size); assert(p);
    size_t i = 0; while (i < 64 && ledger[i].p) ++i; assert(i < 64);
    ledger[i].p = p; ledger[i].size = size;
    live += size; ++blocks; ++calls; requested += size;
    return p;
}
void sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0; while (i < 64 && ledger[i].p != p) ++i;
    assert(i < 64 && live >= ledger[i].size && blocks > 0);
    live -= ledger[i].size; --blocks; ledger[i].p = NULL; ledger[i].size = 0;
    free(p);
}
_Noreturn void sl_rt_abort(void) { fputs("byte API abort\n", stderr); exit(101); }
_Noreturn void sl_rt_panic(const char *s) {
    fprintf(stderr, "byte API panic: %s\n", s); exit(101);
}
SlString *sl_test_bytes_source(void) {
    char text[4096];
    for (size_t i = 0; i < sizeof text; ++i) text[i] = (char)(unsigned char)i;
    return sl_rt_string_new(text, sizeof text);
}
void sl_test_bytes_stage(int64_t n) {
    if (n == 0) {
        assert(phase == -1); phase = 0; start_calls = calls;
    } else if (n == 1) {
        assert(phase == 0); phase = 1;
        cold_calls = calls - start_calls; start_calls = calls; start_bytes = requested;
#ifdef SL_TEST_EXTRA_ALLOCATION
        void *extra = sl_rt_alloc(1);
        sl_rt_free(extra);
#endif
    } else {
        assert(n == 2 && phase == 1); phase = -1;
        warm_calls = calls - start_calls; warm_bytes = requested - start_bytes;
    }
}
int main(void) {
    const uint64_t expected[] = {1, 1, 0, 3, 2, 1, 1, 10, 3, 2};
    const uint64_t expected_bytes[] = {16, 16, 0, 4145, 48, 16, 16, 8232, 88, 48};
    const char *names[] = {"append-string", "append-byte", "clear", "snapshot",
        "limit-error", "reserve-noop", "truncate", "clone", "new-empty", "invalid-new"};
    puts("operation,setup_allocations,allocations_per_call,requested_bytes_per_call");
    for (int64_t mode = 0; mode < 10; ++mode) {
        assert(live == 0 && blocks == 0);
        assert(answer(mode) == 42);
        assert(phase == -1 && live == 0 && blocks == 0);
        if (cold_calls != 13 || warm_calls != expected[mode] * 8)
            fprintf(stderr, "bytes-cost counters: mode=%" PRId64
                    " setup=%" PRIu64 " warm=%" PRIu64 " expected_setup=13 expected_warm=%" PRIu64 "\n",
                    mode, cold_calls, warm_calls, expected[mode] * 8);
        assert(cold_calls == 13 && warm_calls == expected[mode] * 8);
        assert(warm_bytes % 8 == 0);
        assert(warm_bytes == expected_bytes[mode] * 8);
        for (size_t i = 0; i < 64; ++i) assert(!ledger[i].p);
        printf("%s,%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n",
            names[mode], cold_calls, warm_calls / 8, warm_bytes / 8);
    }
    return 0;
}
