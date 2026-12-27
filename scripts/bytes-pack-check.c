#include <assert.h>
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#ifdef NDEBUG
#error "byte packing checks require assertions"
#endif

void sl_rt_bytes_pack_words(uint64_t *, int64_t, int64_t, const char *, int64_t);

int main(int argc, char **argv) {
    if (argc > 1) {
        const char *failure = argv[1];
        uint64_t *words = (uint64_t *)(uintptr_t)1;
        const char *text = (const char *)(uintptr_t)1;
        if (!strcmp(failure, "negative-count"))
            sl_rt_bytes_pack_words(words, -1, 0, text, 0);
        else if (!strcmp(failure, "negative-used"))
            sl_rt_bytes_pack_words(words, 0, INT64_MIN, text, 0);
        else if (!strcmp(failure, "negative-length"))
            sl_rt_bytes_pack_words(words, 0, 0, text, INT64_MIN);
        else if (!strcmp(failure, "overflow"))
            sl_rt_bytes_pack_words(words, 0, INT64_MAX, text, 1);
        else if (!strcmp(failure, "short-count"))
            sl_rt_bytes_pack_words(words, 0, 0, text, 1);
        else if (!strcmp(failure, "short-used"))
            sl_rt_bytes_pack_words(words, 1, 9, text, 0);
        else if (!strcmp(failure, "null-words"))
            sl_rt_bytes_pack_words(NULL, 1, 0, text, 0);
        else if (!strcmp(failure, "null-text"))
            sl_rt_bytes_pack_words(words, 1, 0, NULL, 1);
        else if (!strcmp(failure, "huge-count"))
            sl_rt_bytes_pack_words(words, INT64_MAX, 0, text, 0);
        return 1;
    }
    sl_rt_bytes_pack_words(NULL, 0, 0, NULL, 0);
    unsigned char source[4097], snapshot[4097];
    for (size_t i = 0; i < sizeof source; ++i) source[i] = (unsigned char)i;
    memcpy(snapshot, source, sizeof source);
    const int64_t lengths[] = {0, 1, 7, 8, 9, 31, 32, 33, 255, 256, 257, 4095, 4096, 4097};
    const uint64_t guard = UINT64_C(0xdeadbeef5a5aa5a5);
    for (int64_t used = 0; used < 32; ++used) {
        for (size_t n = 0; n < sizeof lengths / sizeof *lengths; ++n) {
            for (int64_t spare = 0; spare < 3; ++spare) {
                int64_t length = lengths[n];
                int64_t needed = used + length;
                int64_t count = needed / 8 + (needed % 8 != 0) + spare;
                uint64_t allocation[522], before[522];
                for (size_t i = 0; i < sizeof allocation / sizeof *allocation; ++i)
                    allocation[i] = guard;
                memcpy(before, allocation, sizeof allocation);
                uint64_t *words = allocation + 1;
                sl_rt_bytes_pack_words(words, count, used, (const char *)source, length);
                assert(allocation[0] == guard);
                for (int64_t i = 0; i < count * 8; ++i) {
                    unsigned char actual = (unsigned char)(words[i / 8] >> ((i & 7) * 8));
                    unsigned char expected = i >= used && i < needed
                        ? source[i - used] : (unsigned char)(guard >> ((i & 7) * 8));
                    assert(actual == expected);
                }
                for (size_t i = (size_t)count + 1; i < sizeof allocation / sizeof *allocation; ++i)
                    assert(allocation[i] == before[i]);
                assert(!memcmp(source, snapshot, sizeof source));
            }
        }
    }
    return 0;
}
