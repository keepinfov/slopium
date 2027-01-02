#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern uint64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
extern void streams(void) __asm__("sl_fn_6d61696e3a73747265616d73");
int64_t sl_rt_stdio_flush(int64_t);
void *__real_sl_rt_alloc(uint64_t);
int __real_fflush(FILE *);
ssize_t __real_write(int, const void *, size_t);
static int phase, mode, writes, flushes;
void *__wrap_sl_rt_alloc(uint64_t count) {
    void *result = __real_sl_rt_alloc(count);
    assert(result);
    /* Error allocation cannot replace the cause captured before it. */
    if (phase) assert(sl_rt_stdio_flush(0) == -1);
    return result;
}
int __wrap_fflush(FILE *stream) {
    if (!phase) return __real_fflush(stream);
    ++flushes;
    assert((mode == 10 && stream == stdout) || (mode == 11 && stream == stderr));
    if (mode == 10) { errno = EINTR; return EOF; }
    errno = EDOM;
    return 0;
}
ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    if (!phase) return __real_write(fd, bytes, count);
    ++writes;
    assert(fd == (mode == 1 || mode == 6 ? 2 : 1));
    assert(count == (mode == 1 ? 1 : 4));
    assert(memcmp(bytes, mode == 1 ? "\n" : "A\0\xff\n", count) == 0);
    if (mode == 5) { errno = EAGAIN; return -1; }
    if (mode == 6) { errno = EINTR; return -1; }
    if (mode == 9) { errno = EPIPE; return -1; }
    if (mode == 7) return 0;
    if (mode == 8) return 2;
    return (ssize_t)count;
}
int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "streams") == 0) { streams(); return 0; }
    for (mode = 0; mode < 12; ++mode) {
        writes = flushes = 0; phase = 1;
        assert(answer(mode) == 1);
        phase = 0;
        assert(writes == (mode <= 1 || (mode >= 5 && mode <= 9) ? 1 : 0));
        assert(flushes == (mode >= 10 ? 1 : 0));
    }
    return 0;
}
