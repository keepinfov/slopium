#define _GNU_SOURCE
#ifdef NDEBUG
#error "wait oracle requires assertions"
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int64_t sl_rt_io_wait(int64_t, int64_t, int64_t, int64_t, int64_t);
int64_t sl_rt_last_error(void);
int __real_poll(struct pollfd *, nfds_t, int);
int __real_clock_gettime(clockid_t, struct timespec *);
int __real_fcntl(int, int, ...);
int __real_fstat(int, struct stat *);

static int mode, main_calls, cancel_calls, clock_calls, metadata_calls;
static int clock_fake, clock_fail_at, clock_bad, metadata_fail;
static int64_t now_ns, step_ns;
static int timeouts[4], timeout_count;

enum { REAL, READY, INTERRUPTED, POLL_FAILURE, DATA_INVALID, DATA_ERROR,
       POLL_TIMEOUT, CANCEL_INTERRUPTED, CANCEL_AFTER_READY, CANCEL_ERROR,
       CANCEL_INVALID };

static void reset(void) {
    mode = REAL; main_calls = cancel_calls = clock_calls = metadata_calls = 0;
    clock_fake = clock_fail_at = clock_bad = metadata_fail = 0;
    now_ns = step_ns = 0; timeout_count = 0;
}
int __wrap_fcntl(int fd, int command, ...) {
    ++metadata_calls;
    if (metadata_fail == 1) { errno = EACCES; return -1; }
    return __real_fcntl(fd, command, 0);
}
int __wrap_fstat(int fd, struct stat *out) {
    ++metadata_calls;
    if (metadata_fail == 2) { errno = EIO; return -1; }
    return __real_fstat(fd, out);
}
int __wrap_clock_gettime(clockid_t which, struct timespec *out) {
    assert(which == CLOCK_MONOTONIC); ++clock_calls;
    if (clock_calls == clock_fail_at) { errno = ENOSYS; return -1; }
    if (clock_bad) {
        out->tv_sec = clock_bad == 1 ? INT64_MAX / 1000000000 + 1 : 0;
        out->tv_nsec = clock_bad == 2 ? 1000000000 : clock_bad == 3 ? -1 : 0;
        return 0;
    }
    if (!clock_fake) return __real_clock_gettime(which, out);
    out->tv_sec = now_ns / 1000000000;
    out->tv_nsec = now_ns % 1000000000;
    now_ns += step_ns;
    return 0;
}
int __wrap_poll(struct pollfd *sources, nfds_t count, int timeout) {
    assert(count == 1 || count == 2);
    if (count == 2) assert(sources[1].events == 0);
    if (sources[0].events == 0) {
        ++cancel_calls;
        assert(count == 1 && timeout == 0);
        if (mode == CANCEL_INTERRUPTED) { errno = EINTR; return -1; }
        if (mode == CANCEL_ERROR) { sources[0].revents = POLLERR; return 1; }
        if (mode == CANCEL_INVALID) { sources[0].revents = POLLNVAL; return 1; }
        if (mode == CANCEL_AFTER_READY && main_calls) {
            sources[0].revents = POLLHUP; return 1;
        }
        if (mode != REAL) return 0;
    } else {
        ++main_calls;
        if (main_calls <= timeout_count) assert(timeout == timeouts[main_calls - 1]);
        if (mode == POLL_FAILURE) { errno = ENOBUFS; return -1; }
        if (mode == INTERRUPTED && main_calls <= 2) { errno = EINTR; return -1; }
        if (mode == POLL_TIMEOUT) return 0;
        if (mode != REAL) {
            sources[0].revents = mode == DATA_INVALID ? POLLNVAL :
                mode == DATA_ERROR ? POLLERR : sources[0].events;
            return 1;
        }
    }
    return __real_poll(sources, count, timeout);
}
/* Fortified headers can select this symbol under ASan. Retain the checked
 * span condition before routing the same call through the fault oracle. */
int __wrap___poll_chk(struct pollfd *sources, nfds_t count, int timeout, size_t bytes) {
    assert(count <= bytes / sizeof(*sources));
    return __wrap_poll(sources, count, timeout);
}
static void failure(int64_t fd, int64_t cancel, int enabled, int interest,
                    int64_t deadline, int code) {
    assert(sl_rt_io_wait(fd, cancel, enabled, interest, deadline) == -1);
    assert(sl_rt_last_error() == code);
}
static void close_pair(int pair[2]) {
    assert(close(pair[0]) == 0); assert(close(pair[1]) == 0);
}
static int64_t real_now(void) {
    struct timespec t; assert(__real_clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static void real_wakeup(void) {
    int data[2], cancel[2];
    assert(pipe2(data, O_NONBLOCK | O_CLOEXEC) == 0);
    assert(pipe2(cancel, O_NONBLOCK | O_CLOEXEC) == 0);
    assert(write(cancel[1], "ignored", 7) == 7);
    pid_t child = fork(); assert(child >= 0);
    if (child == 0) {
        assert(close(cancel[0]) == 0); close_pair(data);
        struct timespec delay = {0, 20000000};
        assert(nanosleep(&delay, NULL) == 0);
        assert(close(cancel[1]) == 0); exit(0);
    }
    assert(close(cancel[1]) == 0);
    reset(); assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, real_now() + 2000000000) == 1);
    assert(sl_rt_last_error() == 0);
    assert(main_calls <= 2 && cancel_calls <= 5);
    char bytes[8]; assert(read(cancel[0], bytes, sizeof(bytes)) == 7);
    assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, 0) == 1);
    int status; assert(waitpid(child, &status, 0) == child);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    assert(close(cancel[0]) == 0); close_pair(data);
}
int main(void) {
    int data[2], cancel[2];
    assert(pipe2(data, O_NONBLOCK | O_CLOEXEC) == 0);
    assert(pipe2(cancel, O_NONBLOCK | O_CLOEXEC) == 0);
    reset(); failure(-1, -1, 0, 0, -1, EBADF);
    failure((int64_t)INT_MAX + 1, -1, 0, 0, -1, EBADF);
    failure(data[0], -1, 2, 0, -1, EINVAL);
    failure(data[0], -1, 0, 2, -1, EINVAL);
    failure(data[0], -1, 0, 0, -2, EINVAL);
    failure(data[0], (int64_t)INT_MAX + 1, 1, 0, -1, EBADF);
    assert(main_calls == 0 && clock_calls == 0 && metadata_calls == 0);
    failure(data[0], cancel[1], 1, 0, -1, EINVAL);
    int ordinary = open("/dev/null", O_RDONLY | O_CLOEXEC); assert(ordinary >= 0);
    failure(data[0], ordinary, 1, 0, -1, EINVAL); assert(close(ordinary) == 0);
    reset(); metadata_fail = 1; failure(data[0], cancel[0], 1, 0, -1, EACCES);
    reset(); metadata_fail = 2; failure(data[0], cancel[0], 1, 0, -1, EIO);
    assert(write(cancel[1], "ignored", 7) == 7);
    assert(write(data[1], "x", 1) == 1);
    reset(); assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, -1) == 0);
    if (main_calls != 1 || cancel_calls != 2 || clock_calls != 0)
        fprintf(stderr, "poll oracle counters: main=%d cancel=%d clock=%d\n", main_calls, cancel_calls, clock_calls);
    assert(main_calls == 1 && cancel_calls == 2 && clock_calls == 0);
    reset(); assert(sl_rt_io_wait(data[1], -1, 0, 1, -1) == 0);
    reset(); assert(sl_rt_io_wait(data[0], -1, 0, 0, 0) == 2);
    assert(main_calls == 0 && clock_calls == 1 && sl_rt_last_error() == 0);
    reset(); mode = POLL_FAILURE; failure(data[0], -1, 0, 0, -1, ENOBUFS);
    reset(); mode = DATA_INVALID; failure(data[0], -1, 0, 0, -1, EBADF);
    reset(); mode = DATA_ERROR; assert(sl_rt_io_wait(data[0], -1, 0, 0, -1) == 0);
    reset(); mode = CANCEL_ERROR; failure(data[0], cancel[0], 1, 0, -1, EIO);
    reset(); mode = CANCEL_INVALID; failure(data[0], cancel[0], 1, 0, -1, EBADF);
    reset(); clock_fail_at = 1; failure(data[0], -1, 0, 0, INT64_MAX, ENOSYS);
    assert(main_calls == 0);
    reset(); clock_fail_at = 2; failure(data[0], -1, 0, 0, INT64_MAX, ENOSYS);
    assert(main_calls == 1);
    for (int bad = 1; bad <= 3; ++bad) {
        reset(); clock_bad = bad;
        failure(data[0], -1, 0, 0, INT64_MAX, EOVERFLOW);
        assert(main_calls == 0);
    }
    const int64_t remaining[] = {1, 999999, 1000000, 1000001, INT64_MAX};
    const int expected[] = {1, 1, 1, 2, INT_MAX};
    for (int i = 0; i < 5; ++i) {
        reset(); mode = READY; clock_fake = 1; timeout_count = 1; timeouts[0] = expected[i];
        assert(sl_rt_io_wait(data[0], -1, 0, 0, remaining[i]) == 0);
        assert(main_calls == 1 && clock_calls == 2);
    }
    reset(); mode = INTERRUPTED; clock_fake = 1; now_ns = 1000000; step_ns = 2000000;
    timeout_count = 3; timeouts[0] = 9; timeouts[1] = 7; timeouts[2] = 5;
    assert(sl_rt_io_wait(data[0], -1, 0, 0, 10000000) == 0);
    assert(main_calls == 3 && clock_calls == 4);
    reset(); mode = POLL_TIMEOUT; clock_fake = 1; step_ns = 500000;
    assert(sl_rt_io_wait(data[0], -1, 0, 0, 1000000) == 2);
    assert(main_calls == 1 && clock_calls == 3);
    reset(); mode = READY; clock_fake = 1; step_ns = 1000000;
    assert(sl_rt_io_wait(data[0], -1, 0, 0, 1000000) == 2);
    assert(main_calls == 1);
    reset(); mode = CANCEL_INTERRUPTED; clock_fake = 1; step_ns = 6000000;
    assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, 10000000) == 2);
    assert(main_calls == 0 && cancel_calls == 3 && clock_calls == 3);
    reset(); mode = CANCEL_AFTER_READY; clock_fake = 1; clock_fail_at = 2;
    assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, 1) == 1);
    assert(clock_calls == 1 && main_calls == 1 && sl_rt_last_error() == 0);
    reset(); assert(close(cancel[1]) == 0);
    assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, 0) == 1);
    assert(main_calls == 0 && clock_calls == 0 && sl_rt_last_error() == 0);
    assert(close(cancel[0]) == 0); close_pair(data);
    real_wakeup();
    reset();
    assert(pipe2(data, O_NONBLOCK | O_CLOEXEC) == 0);
    const unsigned char tail[] = {0, 255};
    assert(write(data[1], tail, sizeof(tail)) == (ssize_t)sizeof(tail));
    assert(close(data[1]) == 0);
    assert(sl_rt_io_wait(data[0], -1, 0, 0, -1) == 0);
    unsigned char received[2];
    assert(read(data[0], received, sizeof(received)) == 2);
    assert(received[0] == 0 && received[1] == 255);
    assert(sl_rt_io_wait(data[0], -1, 0, 0, -1) == 0);
    assert(read(data[0], received, sizeof(received)) == 0);
    assert(close(data[0]) == 0);
    reset();
#ifdef SL_TEST_VALGRIND_STDIO
    extern void sl_test_stdio_release_stdin(void);
    sl_test_stdio_release_stdin();
#else
    assert(close(0) == 0 || errno == EBADF);
#endif
    assert(pipe2(data, O_NONBLOCK | O_CLOEXEC) == 0 && data[0] == 0);
    assert(sl_rt_io_wait(data[1], -1, 0, 1, -1) == 0); close_pair(data);
    assert(pipe2(cancel, O_NONBLOCK | O_CLOEXEC) == 0 && cancel[0] == 0);
    assert(pipe2(data, O_NONBLOCK | O_CLOEXEC) == 0);
    assert(close(cancel[1]) == 0);
    assert(sl_rt_io_wait(data[0], cancel[0], 1, 0, 0) == 1);
    assert(close(cancel[0]) == 0); close_pair(data);
    puts("descriptor-wait-check: native wait assertions ... ok");
    return 0;
}
