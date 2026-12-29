#define _GNU_SOURCE
#ifdef NDEBUG
#error "public waiting oracle requires assertions"
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
extern int64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
int64_t sl_rt_io_read(int64_t, uint64_t *, int64_t, int64_t, int64_t);
void *__real_sl_rt_alloc(uint64_t);
void __real_sl_rt_free(void *);
int __real_pipe2(int *, int);
int __real_close(int);
ssize_t __real_read(int, void *, size_t);
ssize_t __real_write(int, const void *, size_t);
static struct { void *p; uint64_t size; } ledger[256];
static int fds[16], fd_count, mode, phase = -1, expect_zero, set_error;
static int waits, reads, writes, delivered;
static uint64_t calls, requested, live, blocks, start_calls, start_bytes;
static uint64_t measured_calls, measured_bytes;
static void slot(int code) {
    uint64_t word = 0;
    if (!code) { assert(sl_rt_io_read(fds[0], &word, 1, 0, 0) == 0); return; }
    set_error = code; assert(sl_rt_io_read(fds[0], &word, 1, 0, 1) == -1); set_error = 0;
}
void *__wrap_sl_rt_alloc(uint64_t size) {
    void *p = __real_sl_rt_alloc(size); assert(p);
    size_t i = 0; while (i < 256 && ledger[i].p) ++i; assert(i < 256);
    ledger[i].p = p; ledger[i].size = size;
    ++calls; requested += size; live += size; ++blocks;
    if (fd_count) slot(EBADF);
    return p;
}
void __wrap_sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0; while (i < 256 && ledger[i].p != p) ++i;
    assert(i < 256 && blocks > 0 && live >= ledger[i].size);
    live -= ledger[i].size; --blocks; ledger[i].p = NULL; ledger[i].size = 0;
    __real_sl_rt_free(p);
}
int __wrap_pipe2(int *out, int flags) {
    int result = __real_pipe2(out, flags);
    if (!result) {
        assert(flags == (O_NONBLOCK | O_CLOEXEC) && fd_count <= 14);
        if (expect_zero && !fd_count) assert(out[0] == 0);
        fds[fd_count++] = out[0]; fds[fd_count++] = out[1];
    }
    return result;
}
int __wrap_close(int fd) {
    int i = 0; while (i < fd_count && fds[i] != fd) ++i;
    assert(i < fd_count); fds[i] = fds[--fd_count];
    return __real_close(fd);
}
int64_t __wrap_sl_rt_io_wait(int64_t fd, int64_t cancel, int64_t enabled,
                            int64_t interest, int64_t deadline) {
    assert(phase == 0 && fd >= 0 && cancel >= 0 && enabled == 1);
    assert(deadline == 1000000000);
    assert(interest == ((mode >= 8 && mode <= 12) || mode == 19 || mode == 22 ? 0 : 1));
    ++waits; slot(0);
    if ((mode == 1 && waits == 2) || mode == 11) return 1;
    if ((mode == 2 && waits == 2) || mode == 12) return 2;
    if ((mode == 3 || mode == 7) && waits == 2) { slot(mode == 7 ? ENOSYS : EIO); return -1; }
    if (mode == 18 || mode == 22) { slot(mode == 18 ? EINVAL : ENOSYS); return -1; }
    return 0;
}
ssize_t __wrap_read(int fd, void *out, size_t count) {
    if (set_error) { errno = set_error; return -1; }
    if (phase != 0) return __real_read(fd, out, count);
    ++reads;
    if (mode == 8) {
        if (reads <= 2) { errno = reads == 1 ? EINTR : EAGAIN; return -1; }
        assert(count == 40); ((unsigned char *)out)[0] = 0; ((unsigned char *)out)[1] = 255; return 2;
    }
    if (mode == 9) return 0;
    errno = EIO; return -1;
}
ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    if (phase != 0) return __real_write(fd, bytes, count);
    ++writes;
    assert(count == (size_t)(6 - delivered));
    assert(memcmp(bytes, "abcdef" + delivered, count) == 0);
    if ((mode == 4 && writes <= 2) || (mode == 21 && (writes == 2 || writes == 3))) {
        errno = writes == (mode == 4 ? 1 : 2) ? EINTR : EAGAIN; return -1;
    }
    if (mode == 5 && writes == 2) return 0;
    if (mode == 6 && writes == 2) { errno = EPIPE; return -1; }
    ssize_t n = __real_write(fd, bytes, count > 2 ? 2 : count); assert(n > 0); delivered += (int)n; return n;
}
int64_t sl_test_wait_errno(void) {
    if (mode == 3 || mode == 10 || mode == 19) return EIO;
    if (mode == 7 || mode == 22) return ENOSYS;
    if (mode == 6) return EPIPE;
    if (mode == 18) return EINVAL;
    return 0;
}
void sl_test_wait_stage(int64_t number) {
    if (!number) {
        assert(phase == -1); phase = 0; waits = reads = writes = delivered = 0;
        start_calls = calls; start_bytes = requested;
#ifdef SL_TEST_EXTRA_ALLOCATION
        void *extra = __wrap_sl_rt_alloc(1); __wrap_sl_rt_free(extra);
#endif
    } else {
        assert(number == 1 && phase == 0); phase = -1;
        measured_calls = calls - start_calls; measured_bytes = requested - start_bytes;
        static const int expected_waits[] = {3,2,2,2,5,2,2,2,3,1,1,1,1,1,0,0,0,0,1,1,0,5,1};
        static const int expected_reads[] = {0,0,0,0,0,0,0,0,3,1,1,0,0,0,0,0,0,0,0,1,0,0,0};
        static const int expected_writes[] = {3,1,1,1,5,2,2,1,0,0,0,0,0,1,0,0,0,0,0,0,0,5,0};
        assert(waits == expected_waits[mode] && reads == expected_reads[mode] && writes == expected_writes[mode]);
        static const uint64_t expected_calls[] = {10,9,9,9,16,9,9,9,10,4,4,4,4,3,2,1,2,2,6,6,1,16,4};
        static const uint64_t expected_bytes[] = {160,192,192,192,288,176,176,192,192,56,80,96,96,48,24,16,48,48,144,160,16,288,96};
        assert(measured_calls == expected_calls[mode]);
        assert(measured_bytes == expected_bytes[mode]);
    }
}
int main(void) {
    puts("mode,allocations,requested_bytes");
    int saved = dup(0);
    for (int zero = 0; zero < 2; ++zero) {
        if (zero && saved >= 0) assert(__real_close(0) == 0);
        expect_zero = zero;
        for (mode = 0; mode < 23; ++mode) {
            assert(phase == -1 && live == 0 && blocks == 0 && fd_count == 0);
            assert(answer(mode) == 42);
            assert(phase == -1 && live == 0 && blocks == 0 && fd_count == 0);
            printf("%d,%" PRIu64 ",%" PRIu64 "\n", mode, measured_calls, measured_bytes);
        }
        if (zero && saved >= 0) { assert(dup2(saved, 0) == 0); }
    }
    if (saved >= 0) assert(__real_close(saved) == 0);
    return 0;
}
