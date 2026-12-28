#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int64_t sl_rt_io_pipe(int64_t *, int64_t);
int64_t sl_rt_io_read(int64_t, uint64_t *, int64_t, int64_t, int64_t);
int64_t sl_rt_io_write(int64_t, const char *, int64_t, int64_t, int64_t);
int64_t sl_rt_io_error_kind(int64_t);
int64_t sl_rt_last_error(void);
#ifdef SL_TEST_VALGRIND_STDIO
void sl_test_stdio_release_stdin(void);
#endif

enum Fault { NONE, PIPE_FAIL, READ_INTR, WRITE_INTR, WRITE_ZERO,
             MASK_FAIL, PENDING_FAIL, RESTORE_FAIL, DRAIN_FAIL };
static enum Fault fault;
static int pipe_calls, read_calls, write_calls, mask_calls;
static int watched_read = -2, watched_write = -2;
int __real_pipe2(int *, int);
ssize_t __real_read(int, void *, size_t);
ssize_t __real_write(int, const void *, size_t);
int __real_sigprocmask(int, const sigset_t *, sigset_t *);
int __real_sigpending(sigset_t *);
int __real_sigtimedwait(const sigset_t *, siginfo_t *, const struct timespec *);
int __wrap_pipe2(int *fds, int flags) {
    ++pipe_calls;
    if (fault == PIPE_FAIL) { errno = EMFILE; return -1; }
    return __real_pipe2(fds, flags);
}
ssize_t __wrap_read(int fd, void *out, size_t count) {
    if (fd == watched_read) {
        ++read_calls;
        if (fault == READ_INTR) { errno = EINTR; return -1; }
    }
    return __real_read(fd, out, count);
}
ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    if (fd == watched_write) {
        ++write_calls;
        if (fault == WRITE_INTR) { errno = EINTR; return -1; }
        if (fault == WRITE_ZERO) return 0;
    }
    return __real_write(fd, bytes, count);
}
int __wrap_sigprocmask(int how, const sigset_t *set, sigset_t *old) {
    if (set) ++mask_calls;
    if ((fault == MASK_FAIL && set && how == SIG_BLOCK) ||
        (fault == RESTORE_FAIL && set && how == SIG_SETMASK)) {
        errno = EIO; return -1;
    }
    int result = __real_sigprocmask(how, set, old);
    if (result == 0) errno = ERANGE; /* Cleanup must not replace the write cause. */
    return result;
}
int __wrap_sigpending(sigset_t *set) {
    if (fault == PENDING_FAIL) { errno = EIO; return -1; }
    return __real_sigpending(set);
}
int __wrap_sigtimedwait(const sigset_t *set, siginfo_t *info, const struct timespec *wait) {
    if (fault == DRAIN_FAIL) { errno = EIO; return -1; }
    return __real_sigtimedwait(set, info, wait);
}
static void pair(int64_t out[2]) {
    assert(sl_rt_io_pipe(out, 2) == 0 && sl_rt_last_error() == 0);
    watched_read = (int)out[0]; watched_write = (int)out[1];
}
static void end_pair(const int64_t fds[2]) {
    assert(close((int)fds[0]) == 0 && close((int)fds[1]) == 0);
    watched_read = watched_write = -2;
}
static void shape_and_flags(void) {
    int64_t out[2] = {-77, -88};
    for (int count = -1; count <= 3; ++count) {
        if (count == 2) continue;
        int before = pipe_calls;
        assert(sl_rt_io_pipe(out, count) == -1 && sl_rt_last_error() == EINVAL);
        assert(pipe_calls == before && out[0] == -77 && out[1] == -88);
    }
    assert(sl_rt_io_pipe(NULL, 2) == -1 && sl_rt_last_error() == EINVAL);
    fault = PIPE_FAIL; int before = pipe_calls;
    assert(sl_rt_io_pipe(out, 2) == -1 && sl_rt_last_error() == EMFILE);
    assert(pipe_calls == before + 1 && out[0] == -77 && out[1] == -88); fault = NONE;
    pair(out);
    for (int i = 0; i < 2; ++i) {
        assert(fcntl((int)out[i], F_GETFD) & FD_CLOEXEC);
        assert(fcntl((int)out[i], F_GETFL) & O_NONBLOCK);
    }
    end_pair(out);
}
static void exact_bytes_and_spare(void) {
    int64_t fds[2]; pair(fds);
    char input[256]; for (int i = 0; i < 256; ++i) input[i] = (char)i;
    uint64_t words[40]; memset(words, 0xa5, sizeof words);
    write_calls = read_calls = 0;
    assert(sl_rt_io_write(fds[1], input, 256, 0, 256) == 256);
    assert(write_calls == 1 && sl_rt_last_error() == 0);
    assert(sl_rt_io_read(fds[0], words, 40, 3, 256) == 256);
    assert(read_calls == 1 && sl_rt_last_error() == 0);
    for (int i = 0; i < 320; ++i) {
        int byte = (int)((words[i / 8] >> ((i % 8) * 8)) & 255);
        assert(byte == (i >= 3 && i < 259 ? i - 3 : 0xa5));
    }
    end_pair(fds);
}
static void ranges_before_syscalls(void) {
    int64_t fds[2]; pair(fds); uint64_t words[2] = {0, 0};
    read_calls = write_calls = mask_calls = 0;
    const int64_t bad[][3] = {{-1, 0, 1}, {2, -1, 1}, {2, 0, -1},
                              {2, INT64_MAX, 1}, {1, 8, 1}, {INT64_MAX, 0, 1}};
    for (size_t i = 0; i < sizeof bad / sizeof *bad; ++i)
        assert(sl_rt_io_read(fds[0], words, bad[i][0], bad[i][1], bad[i][2]) == -1 && sl_rt_last_error() == EINVAL);
    assert(sl_rt_io_read(fds[0], NULL, 1, 0, 1) == -1 && sl_rt_last_error() == EINVAL);
    const int64_t spans[][3] = {{-1, 0, 0}, {3, -1, 1}, {3, 0, -1}, {3, 4, 0}, {3, 2, 2}, {3, INT64_MAX, 1}};
    for (size_t i = 0; i < sizeof spans / sizeof *spans; ++i)
        assert(sl_rt_io_write(fds[1], "abc", spans[i][0], spans[i][1], spans[i][2]) == -1 && sl_rt_last_error() == EINVAL);
    assert(sl_rt_io_write(fds[1], NULL, 1, 0, 1) == -1 && sl_rt_last_error() == EINVAL);
    assert(sl_rt_io_read((int64_t)INT_MAX + 1, words, 2, 0, 1) == -1 && sl_rt_last_error() == EBADF);
    assert(sl_rt_io_write((int64_t)INT_MAX + 1, "a", 1, 0, 1) == -1 && sl_rt_last_error() == EBADF);
    assert(read_calls == 0 && write_calls == 0 && mask_calls == 0);
    assert(words[0] == 0 && words[1] == 0); end_pair(fds);
}
static void zero_eof_interruption(void) {
    int64_t fds[2]; pair(fds); uint64_t word = 0;
    read_calls = write_calls = mask_calls = 0;
    assert(sl_rt_io_read(fds[0], &word, 1, 0, 0) == 0 && sl_rt_last_error() == 0);
    assert(sl_rt_io_write(fds[1], NULL, 0, 0, 0) == 0 && sl_rt_last_error() == 0);
    assert(read_calls == 0 && write_calls == 0 && mask_calls == 0);
    assert(sl_rt_io_read(fds[0], &word, 1, 0, 1) == -1 && sl_rt_last_error() == EAGAIN);
    fault = READ_INTR; read_calls = 0;
    assert(sl_rt_io_read(fds[0], &word, 1, 0, 1) == -1 && sl_rt_last_error() == EINTR && read_calls == 1);
    fault = WRITE_INTR; write_calls = 0;
    assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EINTR && errno == EINTR && write_calls == 1);
    fault = WRITE_ZERO; write_calls = 0;
    assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == 0 && sl_rt_last_error() == 0 && write_calls == 1);
    fault = NONE; assert(close((int)fds[1]) == 0);
    assert(sl_rt_io_read(fds[0], &word, 1, 0, 1) == 0 && sl_rt_last_error() == 0);
    assert(close((int)fds[0]) == 0); watched_read = watched_write = -2;
}
static void signal_setup_errors(void) {
    int64_t fds[2]; pair(fds); sigset_t before, after;
    assert(__real_sigprocmask(SIG_SETMASK, NULL, &before) == 0);
    for (int i = 0; i < 2; ++i) {
        fault = i ? PENDING_FAIL : MASK_FAIL; write_calls = 0;
        assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EIO && errno == EIO);
        assert(write_calls == 0);
        assert(__real_sigprocmask(SIG_SETMASK, NULL, &after) == 0);
        for (int s = 1; s < NSIG; ++s) assert(sigismember(&before, s) == sigismember(&after, s));
    }
    fault = NONE; end_pair(fds);
}
static void pending_signal_preserved(void) {
    int64_t fds[2]; pair(fds); assert(close((int)fds[0]) == 0);
    sigset_t set, old, pending; sigemptyset(&set); sigaddset(&set, SIGPIPE);
    assert(__real_sigprocmask(SIG_BLOCK, &set, &old) == 0 && raise(SIGPIPE) == 0);
    assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EPIPE && errno == EPIPE);
    assert(sigpending(&pending) == 0 && sigismember(&pending, SIGPIPE) == 1);
    struct timespec zero = {0, 0}; assert(sigtimedwait(&set, NULL, &zero) == SIGPIPE);
    assert(__real_sigprocmask(SIG_SETMASK, &old, NULL) == 0 && close((int)fds[1]) == 0);
    watched_read = watched_write = -2;
}
static void closed_pipe_survives(void) {
    int64_t fds[2]; pair(fds); assert(close((int)fds[0]) == 0);
    for (int i = 0; i < 3; ++i) {
        write_calls = 0;
        assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EPIPE && errno == EPIPE && write_calls == 1);
    }
    assert(close((int)fds[1]) == 0); watched_read = watched_write = -2;
}
static void backpressure_and_partial_write(void) {
    int64_t fds[2]; pair(fds);
    int capacity = fcntl((int)fds[1], F_GETPIPE_SZ);
    assert(capacity >= 4096 && capacity <= 16 * 1024 * 1024);
    char block[4096] = {0};
    while (__real_write((int)fds[1], block, sizeof block) > 0) {}
    assert(errno == EAGAIN || errno == EWOULDBLOCK);
    write_calls = 0;
    assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EAGAIN && write_calls == 1);
    assert(__real_read((int)fds[0], block, sizeof block) == (ssize_t)sizeof block);
    int64_t count = (int64_t)capacity * 2;
    char *large = calloc((size_t)count, 1); assert(large != NULL);
    write_calls = 0;
    int64_t wrote = sl_rt_io_write(fds[1], large, count, 0, count);
    assert(wrote > 0 && wrote < count && write_calls == 1 && sl_rt_last_error() == 0);
    free(large); end_pair(fds);
}
static void ignored_signal_and_mask(void) {
    int64_t fds[2]; pair(fds); assert(close((int)fds[0]) == 0);
    sigset_t before, after;
    assert(__real_sigprocmask(SIG_SETMASK, NULL, &before) == 0);
    assert(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
    assert(sl_rt_io_write(fds[1], "x", 1, 0, 1) == -1 && sl_rt_last_error() == EPIPE && errno == EPIPE);
    struct sigaction action;
    assert(sigaction(SIGPIPE, NULL, &action) == 0 && action.sa_handler == SIG_IGN);
    assert(__real_sigprocmask(SIG_SETMASK, NULL, &after) == 0);
    for (int s = 1; s < NSIG; ++s) assert(sigismember(&before, s) == sigismember(&after, s));
    assert(signal(SIGPIPE, SIG_DFL) != SIG_ERR && close((int)fds[1]) == 0);
    watched_read = watched_write = -2;
}
static void classifier_preserves_slots(void) {
    assert(sl_rt_io_write(-1, "x", 1, 0, 1) == -1);
    const int64_t errors[][2] = {{EAGAIN,1},{EINTR,2},{ETIMEDOUT,3},{ECANCELED,4},
        {EBADF,5},{EPIPE,5},{ECONNRESET,6},{EINVAL,7},{EMFILE,8},{ENFILE,8},
        {ENOMEM,8},{ENOBUFS,8},{ENOSPC,8},{EOVERFLOW,8},{EIO,0},{0,0}};
    errno = ENOTTY;
    for (size_t i = 0; i < sizeof errors / sizeof *errors; ++i) {
        assert(sl_rt_io_error_kind(errors[i][0]) == errors[i][1]);
        assert(errno == ENOTTY && sl_rt_last_error() == EBADF);
    }
}
/* These children deliberately take the no-unwind panic path. Release only the
 * raw fixture-created descriptors at exit, so memory tools do not mistake the
 * intended process termination for a leak in an ordinary owner cleanup path. */
static int panic_fds[2] = {-1, -1};
static void release_panic_fixture(void) {
    for (int i = 0; i < 2; ++i) if (panic_fds[i] >= 0) (void)close(panic_fds[i]);
}
static void fatal_control_plane(enum Fault mode) {
    pid_t pid = fork(); assert(pid >= 0);
    if (pid == 0) {
        int64_t fds[2]; pair(fds);
        panic_fds[0] = (int)fds[0]; panic_fds[1] = (int)fds[1];
        assert(atexit(release_panic_fixture) == 0);
        if (mode == DRAIN_FAIL) { assert(close((int)fds[0]) == 0); panic_fds[0] = -1; }
        fault = mode;
        (void)sl_rt_io_write(fds[1], "x", 1, 0, 1);
        _exit(92);
    }
    int status; assert(waitpid(pid, &status, 0) == pid);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 101);
}
static void fd_zero(void) {
    pid_t pid = fork(); assert(pid >= 0);
    if (pid == 0) {
#ifdef SL_TEST_VALGRIND_STDIO
        sl_test_stdio_release_stdin();
#else
        (void)close(0);
#endif
        int64_t fds[2]; pair(fds); assert(fds[0] == 0);
        assert(sl_rt_io_write(fds[1], "z", 1, 0, 1) == 1);
        uint64_t word = 0; assert(sl_rt_io_read(0, &word, 1, 0, 1) == 1 && word == 'z');
        end_pair(fds); exit(0);
    }
    int status; assert(waitpid(pid, &status, 0) == pid);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
}
int main(void) {
    assert(signal(SIGPIPE, SIG_DFL) != SIG_ERR);
    shape_and_flags(); exact_bytes_and_spare(); ranges_before_syscalls();
    zero_eof_interruption(); signal_setup_errors(); pending_signal_preserved();
    closed_pipe_survives(); backpressure_and_partial_write();
    ignored_signal_and_mask(); classifier_preserves_slots();
    fatal_control_plane(RESTORE_FAIL); fatal_control_plane(DRAIN_FAIL); fd_zero();
    puts("descriptor-io-check: syscall, bounds, binary, signal and fd0 assertions ... ok");
    return 0;
}
