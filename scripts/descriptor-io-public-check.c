#define _GNU_SOURCE
#ifdef NDEBUG
#error "public descriptor I/O oracle requires assertions"
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

extern int64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
int64_t sl_rt_io_read(int64_t, uint64_t *, int64_t, int64_t, int64_t);
void *__real_sl_rt_alloc(uint64_t);
void __real_sl_rt_free(void *);
int __real_pipe2(int *, int);
int __real_close(int);
ssize_t __real_read(int, void *, size_t);
ssize_t __real_write(int, const void *, size_t);
int __real_sigprocmask(int, const sigset_t *, sigset_t *);
int __real_sigpending(sigset_t *);
static struct { void *p; uint64_t size; } ledger[128];
static int fds[16], fd_count, mode, phase = -1, expect_zero;
static int pipe_calls, read_calls, write_calls, close_calls;
static uint64_t calls, requested, live, blocks, start_calls, start_bytes;
static uint64_t measured_calls, measured_bytes;

void *__wrap_sl_rt_alloc(uint64_t size) {
    void *p = __real_sl_rt_alloc(size); assert(p);
    size_t i = 0; while (i < 128 && ledger[i].p) ++i; assert(i < 128);
    ledger[i].p = p; ledger[i].size = size;
    ++calls; requested += size; live += size; ++blocks;
    /* Every allocation deliberately clobbers both errno and the runtime slot.
     * Public Error construction must use the cause captured before allocation. */
    assert(sl_rt_io_read(-1, NULL, 0, 0, 0) == -1);
    return p;
}
void __wrap_sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0; while (i < 128 && ledger[i].p != p) ++i;
    assert(i < 128 && blocks > 0 && live >= ledger[i].size);
    live -= ledger[i].size; --blocks; ledger[i].p = NULL; ledger[i].size = 0;
    __real_sl_rt_free(p);
}
int __wrap_pipe2(int *out, int flags) {
    if (phase == 0) ++pipe_calls;
    if (phase == 0 && mode == 16) { errno = EMFILE; return -1; }
    int result = __real_pipe2(out, flags);
    if (result == 0) {
        assert(flags == (O_NONBLOCK | O_CLOEXEC) && fd_count <= 14);
        if (expect_zero) assert(out[0] == 0);
        for (int i = 0; i < 2; ++i) {
            assert(fcntl(out[i], F_GETFD) & FD_CLOEXEC);
            assert(fcntl(out[i], F_GETFL) & O_NONBLOCK);
            fds[fd_count++] = out[i];
        }
    }
    return result;
}
int __wrap_close(int fd) {
    int i = 0; while (i < fd_count && fds[i] != fd) ++i;
    assert(i < fd_count); fds[i] = fds[--fd_count];
    int result = __real_close(fd); assert(result == 0);
    if (phase == 0) {
        ++close_calls;
        if (mode == 17) { errno = EINTR; return -1; }
    }
    return result;
}
ssize_t __wrap_read(int fd, void *out, size_t count) {
    if (phase != 0) return __real_read(fd, out, count);
    ++read_calls;
    if (mode == 8 || mode == 18) {
        assert(count == 40); ((unsigned char *)out)[0] = 0;
        ((unsigned char *)out)[1] = 255; return 2;
    }
    if (mode == 9) return 0;
    errno = mode == 10 ? EINTR : mode == 11 ? EAGAIN : EIO;
    return -1;
}
ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    if (phase != 0) return __real_write(fd, bytes, count);
    ++write_calls;
    if (mode == 0) return __real_write(fd, bytes, count);
    if (mode == 1) return __real_write(fd, bytes, 2);
    if (mode == 2) return 0;
    errno = mode == 3 ? EINTR : mode == 4 ? EAGAIN : EPIPE;
    return -1;
}
int __wrap_sigprocmask(int how, const sigset_t *set, sigset_t *previous) {
    if (phase == 0 && mode == 19 && set && how == SIG_BLOCK) {
        errno = EIO; return -1;
    }
    int result = __real_sigprocmask(how, set, previous);
    if (result == 0) errno = ERANGE;
    return result;
}
int __wrap_sigpending(sigset_t *set) {
    if (phase == 0 && mode == 20) { errno = EIO; return -1; }
    return __real_sigpending(set);
}
int64_t sl_test_io_errno(void) {
    switch (mode) {
        case 3: case 10: case 17: return EINTR;
        case 4: case 11: return EAGAIN;
        case 5: return EPIPE;
        case 15: case 19: case 20: return EIO;
        case 16: return EMFILE;
        default: return 0;
    }
}
void sl_test_io_stage(int64_t number) {
    if (number == 0) {
        assert(phase == -1); phase = 0;
        pipe_calls = read_calls = write_calls = close_calls = 0;
        start_calls = calls; start_bytes = requested;
#ifdef SL_TEST_EXTRA_ALLOCATION
        void *extra = __wrap_sl_rt_alloc(1); __wrap_sl_rt_free(extra);
#endif
    } else {
        assert(number == 1 && phase == 0); phase = -1;
        measured_calls = calls - start_calls; measured_bytes = requested - start_bytes;
        assert(pipe_calls == (mode == 16 || mode == 21));
        assert(read_calls == (mode == 8 || mode == 9 || mode == 10 || mode == 11 || mode == 15 || mode == 18));
        assert(write_calls == (mode >= 0 && mode <= 5));
        if (close_calls != (mode == 17 || mode == 22))
            fprintf(stderr, "public I/O close timing: mode=%d closes=%d remaining_fds=%d\n", mode, close_calls, fd_count);
        assert(close_calls == (mode == 17 || mode == 22));
    }
}
int main(void) {
    const char *names[] = {"write", "short-write", "write-zero", "write-EINTR",
        "write-EAGAIN", "write-EPIPE", "write-range", "write-noop", "read-data",
        "read-eof", "read-EINTR", "read-EAGAIN", "read-negative", "read-limit",
        "read-noop", "read-cold-error", "pipe-error", "close-EINTR",
        "read-cold-data", "mask-error", "pending-error", "pipe", "close"};
    /* Include the ordinary Error/Result/ReadOutcome and reserve costs, not
     * just backing storage. String arguments are constructed before stage 0. */
    const uint64_t expected_calls[] = {1,1,2,2,2,2,2,1,2,2,2,2,2,2,2,4,4,2,4,2,2,4,1};
    const uint64_t expected_bytes[] = {16,16,48,48,48,48,48,16,32,24,48,48,48,48,24,128,128,48,112,48,48,112,16};
    puts("operation,allocations,requested_bytes");
    int saved = dup(0);
    for (int zero = 0; zero < 2; ++zero) {
        if (zero && saved >= 0) assert(__real_close(0) == 0);
        expect_zero = zero;
        for (mode = 0; mode < 23; ++mode) {
            assert(phase == -1 && live == 0 && blocks == 0 && fd_count == 0);
            assert(answer(mode) == 42);
            assert(phase == -1 && live == 0 && blocks == 0 && fd_count == 0);
            for (size_t i = 0; i < 128; ++i) assert(!ledger[i].p);
            if (measured_calls != expected_calls[mode] || measured_bytes != expected_bytes[mode])
                fprintf(stderr, "public I/O cost: %s actual=%" PRIu64 "/%" PRIu64
                    " expected=%" PRIu64 "/%" PRIu64 "\n", names[mode], measured_calls,
                    measured_bytes, expected_calls[mode], expected_bytes[mode]);
            assert(measured_calls == expected_calls[mode] && measured_bytes == expected_bytes[mode]);
            if (!zero) printf("%s,%" PRIu64 ",%" PRIu64 "\n", names[mode], measured_calls, measured_bytes);
        }
    }
    if (saved >= 0) { assert(dup2(saved, 0) == 0); assert(__real_close(saved) == 0); }
    return 0;
}
