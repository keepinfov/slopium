#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

int64_t sl_rt_stdio_flush(int64_t);
int64_t sl_rt_log_bytes(int64_t, const char *, int64_t);
int64_t sl_rt_last_error(void);
void sl_rt_print_bytes(const char *, int64_t);
void sl_rt_eprint_bytes(const char *, int64_t);
void sl_rt_eprintln_bytes(const char *, int64_t);
int64_t sl_rt_process_spawn(const char *, int64_t, const char *, int64_t,
                            int64_t, int64_t *);

#ifdef STDIO_WRAP
static int flush_calls, writes, pipes, forks, fault, fail_stream;
static int64_t returned;
static const char payload[] = {'A', 0, (char)255, '\n'};
int __real_fflush(FILE *);
int __real_pipe(int *);
pid_t __real_fork(void);
int __wrap_fflush(FILE *stream) {
    assert(stream == stdout || stream == stderr);
    ++flush_calls;
    if (fault == 1 && (fail_stream == 1 ? stream == stdout : stream == stderr)) {
        errno = EINTR;
        return EOF;
    }
    if (fault == 4) { errno = 0; return EOF; }
    errno = EDOM;
    return 0;
}
ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    assert(fd == 1 || fd == 2);
    ++writes;
    assert(count == sizeof payload && memcmp(bytes, payload, count) == 0);
    if (fault == 2) { errno = EAGAIN; return -1; }
    if (fault == 3) { errno = EINTR; return -1; }
    errno = EDOM;
    return (ssize_t)returned;
}
int __wrap_pipe(int *descriptors) {
    ++pipes;
    return __real_pipe(descriptors);
}
pid_t __wrap_fork(void) {
    ++forks;
    assert(flush_calls == 2);
    errno = EAGAIN;
    return -1;
}
static void injected(void) {
    assert(sl_rt_stdio_flush(0) == -1 && sl_rt_last_error() == EINVAL);
    assert(flush_calls == 0);
    for (int stream = 1; stream <= 2; ++stream) {
        fault = 1; fail_stream = stream; flush_calls = 0;
        assert(sl_rt_stdio_flush(stream) == -1 && sl_rt_last_error() == EINTR);
        assert(flush_calls == 1);
        fault = 0;
        assert(sl_rt_stdio_flush(stream) == 0 && sl_rt_last_error() == 0);
        assert(flush_calls == 2);
    }
    fault = 4;
    assert(sl_rt_stdio_flush(1) == -1 && sl_rt_last_error() == EIO);
    fault = 0;
    char huge[4096]; memset(huge, 'x', sizeof huge);
    assert(sl_rt_log_bytes(1, NULL, 1) == -1);
    assert(sl_rt_log_bytes(3, "", 0) == -1);
    assert(sl_rt_log_bytes(1, NULL, -1) == -1);
    assert(sl_rt_log_bytes(1, huge, sizeof huge) == -1);
    assert(sl_rt_last_error() == EOVERFLOW);
    assert(sl_rt_log_bytes(2, "bad\r", 4) == -1);
    assert(sl_rt_log_bytes(1, "bad\n", 4) == -1);
    assert(writes == 0);
    for (fault = 0; fault <= 3; ++fault) {
        for (returned = 0; returned <= 4; ++returned) {
            writes = 0;
            int64_t result = sl_rt_log_bytes(1, payload, 3);
            assert(writes == 1);
            assert(result == (fault == 2 || fault == 3 ? -1 : returned));
            assert(sl_rt_last_error() == (fault == 2 ? EAGAIN : fault == 3 ? EINTR : 0));
        }
    }
    for (int stream = 1; stream <= 2; ++stream) {
        fault = 1; fail_stream = stream; flush_calls = pipes = forks = 0;
        int64_t output = 100;
        assert(sl_rt_process_spawn("/bin/true", 9, "", 0, 1, &output) == 0);
        assert(output == -1 && sl_rt_last_error() == EINTR);
        assert(flush_calls == stream && pipes == 0 && forks == 0);
    }
    fault = 0; flush_calls = pipes = forks = 0;
    int64_t output = 100;
    assert(sl_rt_process_spawn("/bin/true", 9, "", 0, 1, &output) == 0);
    assert(output == -1 && sl_rt_last_error() == EAGAIN);
    assert(flush_calls == 2 && pipes == 1 && forks == 1);
}
#else
static void take_bytes(int fd, void *bytes, size_t count) {
    size_t used = 0;
    while (used < count) {
        ssize_t got = read(fd, (char *)bytes + used, count - used);
        assert(got > 0);
        used += (size_t)got;
    }
}
static void flush_pipe(int stream) {
    assert(sl_rt_stdio_flush(stream) == 0);
    int saved = dup(stream), channel[2];
    assert(saved >= 3 && pipe(channel) == 0);
    assert(dup2(channel[1], stream) == stream);
    assert(close(channel[1]) == 0);
    if (stream == 1) sl_rt_print_bytes("A\0\xff", 3);
    else sl_rt_eprint_bytes("A\0\xff", 3);
    assert(sl_rt_stdio_flush(stream) == 0 && sl_rt_last_error() == 0);
    char bytes[4]; take_bytes(channel[0], bytes, 3);
    assert(memcmp(bytes, "A\0\xff", 3) == 0);
    if (stream == 2) {
        sl_rt_eprintln_bytes("B", 1);
        assert(sl_rt_stdio_flush(stream) == 0);
        take_bytes(channel[0], bytes, 2);
        assert(memcmp(bytes, "B\n", 2) == 0);
    }
    assert(dup2(saved, stream) == stream);
    assert(close(saved) == 0 && close(channel[0]) == 0);
}
static void pipe_signal(int preexisting) {
    sigset_t blocked, previous, pending;
    assert(sigemptyset(&blocked) == 0 && sigaddset(&blocked, SIGPIPE) == 0);
    assert(sigprocmask(SIG_BLOCK, &blocked, &previous) == 0);
    if (preexisting) assert(raise(SIGPIPE) == 0);
    int saved = dup(1), channel[2];
    assert(saved >= 3 && pipe(channel) == 0);
    assert(close(channel[0]) == 0 && dup2(channel[1], 1) == 1);
    assert(close(channel[1]) == 0);
    if (!preexisting) assert(sigprocmask(SIG_SETMASK, &previous, NULL) == 0);
    sl_rt_print_bytes("pending", 7);
    assert(sl_rt_stdio_flush(1) == -1 && sl_rt_last_error() == EPIPE);
    assert(sigpending(&pending) == 0 && sigismember(&pending, SIGPIPE) == preexisting);
    assert(sl_rt_log_bytes(1, "broken", 6) == -1 && sl_rt_last_error() == EPIPE);
    assert(sigpending(&pending) == 0 && sigismember(&pending, SIGPIPE) == preexisting);
    assert(dup2(saved, 1) == 1 && close(saved) == 0);
    clearerr(stdout);
    if (preexisting) {
        struct timespec zero = {0, 0};
        assert(sigtimedwait(&blocked, NULL, &zero) == SIGPIPE);
    }
    assert(sigprocmask(SIG_SETMASK, &previous, NULL) == 0);
}
static void concurrent_records(void) {
    assert(sl_rt_stdio_flush(1) == 0 && sl_rt_stdio_flush(2) == 0);
    int channel[2]; assert(pipe(channel) == 0);
    pid_t children[4];
    for (int worker = 0; worker < 4; ++worker) {
        children[worker] = fork(); assert(children[worker] >= 0);
        if (children[worker] == 0) {
            assert(close(channel[0]) == 0);
            assert(dup2(channel[1], 1) == 1 && close(channel[1]) == 0);
            char body[4095]; memset(body, 'A' + worker, sizeof body);
            for (int row = 0; row < 32; ++row)
                assert(sl_rt_log_bytes(1, body, sizeof body) == 4096);
#ifdef SL_TEST_VALGRIND_STDIO
            /* The raw _exit child does not run the inherited atexit baseline.
             * Close only its three known stdio slots, not arbitrary resources. */
            assert(fclose(stdin) == 0 && fclose(stdout) == 0 && fclose(stderr) == 0);
#else
            assert(close(1) == 0);
#endif
            _exit(0);
        }
    }
    assert(close(channel[1]) == 0);
    int counts[4] = {0};
    for (int row = 0; row < 128; ++row) {
        char record[4096]; take_bytes(channel[0], record, sizeof record);
        int worker = record[0] - 'A'; assert(worker >= 0 && worker < 4);
        for (int i = 0; i < 4095; ++i) assert(record[i] == 'A' + worker);
        assert(record[4095] == '\n'); ++counts[worker];
    }
    char byte; assert(read(channel[0], &byte, 1) == 0);
    assert(close(channel[0]) == 0);
    for (int worker = 0; worker < 4; ++worker) {
        int status; assert(waitpid(children[worker], &status, 0) == children[worker]);
        assert(WIFEXITED(status) && WEXITSTATUS(status) == 0 && counts[worker] == 32);
    }
}
#endif
int main(void) {
#ifdef STDIO_WRAP
    injected();
#else
    flush_pipe(1); flush_pipe(2);
    pipe_signal(0); pipe_signal(1);
    concurrent_records();
#endif
    return 0;
}
