/* Private Slopium experiment driver. No shipped runtime or ABI is changed. */
#ifdef NDEBUG
#error "byte study requires active assertions"
#endif
#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct SlString { uint64_t len, cap; char *ptr; } SlString;
SlString *sl_rt_string_new(const char *, uint64_t);
SlString *sl_rt_string_from_words(const uint64_t *, int64_t, uint64_t, int64_t);
extern int64_t answer(int64_t, int64_t, int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
extern int64_t self_check(void) __asm__("sl_fn_6d61696e3a73656c662d636865636b");

/* Static bookkeeping does not add Slopium allocations or reallocations. */
struct Allocation { void *p; uint64_t size; };
static struct Allocation ledger[4096];
static uint64_t live, blocks, calls, frees, peak;
static uint64_t copies, packs, fills, requested;
static struct Metrics {
    uint64_t allocs, frees, peak_extra, retained, requested, copies, packs, fills;
} cold, warm;
static uint64_t baseline, base_calls, base_frees, base_copies, base_packs;
static uint64_t base_fills, base_requested;
static int phase = -1;

void *sl_rt_alloc(uint64_t size) {
    assert(size <= SIZE_MAX);
    void *p = malloc((size_t)size);
    assert(p != NULL);
    size_t i = 0;
    while (i < 4096 && ledger[i].p != NULL) ++i;
    assert(i < 4096);
    ledger[i] = (struct Allocation){p, size};
    live += size; ++blocks; ++calls; requested += size;
    if (live > peak) peak = live;
    return p;
}
void sl_rt_free(void *p) {
    if (p == NULL) return;
    size_t i = 0;
    while (i < 4096 && ledger[i].p != p) ++i;
    assert(i < 4096 && live >= ledger[i].size && blocks > 0);
    live -= ledger[i].size; --blocks; ++frees;
    ledger[i] = (struct Allocation){0};
    free(p);
}
_Noreturn void sl_rt_abort(void) { fputs("R3 abort\n", stderr); exit(101); }
_Noreturn void sl_rt_panic(const char *s) {
    fprintf(stderr, "R3 panic: %s\n", s); exit(101);
}
void r3_note_copy(uint64_t count) { copies += count; }

static void begin(void) {
    baseline = live; peak = live; base_calls = calls; base_frees = frees;
    base_copies = copies; base_packs = packs; base_fills = fills;
    base_requested = requested;
}
static struct Metrics measure(void) {
    return (struct Metrics){calls - base_calls, frees - base_frees,
        peak - baseline, live, requested - base_requested, copies - base_copies,
        packs - base_packs, fills - base_fills};
}
void r3_stage(int64_t n) {
    if (n == 0) { assert(phase == -1); phase = 0; begin(); }
    else if (n == 1) { assert(phase == 0); cold = measure(); phase = 1; begin(); }
    else { assert(n == 2 && phase == 1); warm = measure(); phase = -1; }
}
SlString *r3_source(int64_t width) {
    assert(width >= 0 && width <= 65536);
    unsigned char source[65536];
    for (int64_t i = 0; i < width; ++i) source[i] = (unsigned char)(i * 73 + 19);
    return sl_rt_string_new((const char *)source, (uint64_t)width);
}
void r3_copy_words(uint64_t *words, int64_t count, int64_t offset,
                   const char *text, int64_t length) {
    assert(count >= 0 && count <= 8192);
    assert(offset >= 0 && length >= 0 && offset <= count * 8);
    assert(length <= count * 8 - offset);
    assert(count == 0 || words != NULL);
    assert(length == 0 || text != NULL);
    for (int64_t i = 0; i < length; ++i) {
        uint64_t at = (uint64_t)(offset + i), shift = (at & 7) * 8;
        uint64_t byte = (unsigned char)text[i];
        words[at / 8] = (words[at / 8] & ~(UINT64_C(255) << shift)) | (byte << shift);
    }
    fills += (uint64_t)length;
}
uint64_t __real_sl_rt_builder_pack_words(uint64_t *, int64_t, uint64_t, int64_t,
                                         const char *, int64_t);
uint64_t __wrap_sl_rt_builder_pack_words(uint64_t *words, int64_t count,
        uint64_t tail, int64_t used, const char *text, int64_t length) {
    assert(length >= 0); packs += (uint64_t)length;
    return __real_sl_rt_builder_pack_words(words, count, tail, used, text, length);
}
SlString *__real_sl_rt_string_from_words(const uint64_t *, int64_t, uint64_t, int64_t);
SlString *__wrap_sl_rt_string_from_words(const uint64_t *words, int64_t count,
                                         uint64_t tail, int64_t used) {
    assert(used >= 0); copies += (uint64_t)used;
    return __real_sl_rt_string_from_words(words, count, tail, used);
}
static void check_empty(void) {
    assert(live == 0 && blocks == 0);
    for (size_t i = 0; i < 4096; ++i) assert(ledger[i].p == NULL);
}
int main(void) {
    check_empty(); assert(self_check() == 42); check_empty();
    const int64_t lengths[] = {0, 1, 7, 8, 9, 63, 64, 65, 255, 256, 257, 4096, 65536};
    const int64_t rounds = 8;
    puts("mode,width,rounds,cold_allocs,cold_requested,cold_retained_above_input,"
         "cold_peak_extra,warm_allocs,warm_requested,warm_peak_extra,"
         "warm_copy_bytes,warm_pack_bytes,warm_fill_bytes");
    for (size_t i = 0; i < sizeof lengths / sizeof *lengths; ++i) {
        int64_t width = lengths[i], expected = 0;
        for (int64_t at = 0; at < width; ++at)
            expected += (int64_t)(unsigned char)(at * 73 + 19) * (1 + (at & 127));
        for (int64_t mode = 0; mode < 5; ++mode) {
            check_empty();
            assert(answer(mode, width, rounds) == expected * rounds);
            check_empty();
            assert(phase == -1);
            assert(cold.retained >= (uint64_t)width + 1 + sizeof(SlString));
            if (mode == 0) assert(warm.allocs == (uint64_t)rounds * 2);
            if (mode == 3) assert(warm.allocs == (uint64_t)rounds * 3);
            if (mode == 2) assert(warm.allocs == 0);
            printf("%" PRId64 ",%" PRId64 ",%" PRId64 ",%" PRIu64 ",%" PRIu64
                   ",%" PRIu64 ",%" PRIu64 ",%" PRIu64 ",%" PRIu64 ",%" PRIu64
                   ",%" PRIu64 ",%" PRIu64 ",%" PRIu64 "\n", mode, width, rounds,
                   cold.allocs, cold.requested,
                   cold.retained - ((uint64_t)width + 1 + sizeof(SlString)),
                   cold.peak_extra, warm.allocs, warm.requested, warm.peak_extra,
                   warm.copies, warm.packs, warm.fills);
        }
    }
    fprintf(stderr, "R3 native: 65 rows, all byte checksums, bounds/reset/clone, zero outstanding allocations ... ok\n");
    return 0;
}
