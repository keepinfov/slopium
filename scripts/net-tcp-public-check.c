#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#ifdef NDEBUG
#error "public TCP oracle requires assertions"
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

extern int64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
extern void *__real_sl_rt_alloc(uint64_t);
extern void __real_sl_rt_free(void *);
extern int64_t __real_sl_rt_fd_adopt(int64_t);
extern int64_t sl_rt_io_read(int64_t, uint64_t *, int64_t, int64_t, int64_t);
extern int __real_socket(int, int, int);
extern int __real_pipe2(int *, int);
extern int __real_close(int);
extern int __real_bind(int, const struct sockaddr *, socklen_t);
extern int __real_accept4(int, struct sockaddr *, socklen_t *, int);
extern int __real_connect(int, const struct sockaddr *, socklen_t);
extern int __real_getsockname(int, struct sockaddr *, socklen_t *);
extern int __real_getpeername(int, struct sockaddr *, socklen_t *);
extern int __real_shutdown(int, int);
extern int __real_clock_gettime(clockid_t, struct timespec *);

static struct { void *p; uint64_t size; } allocations[256];
static struct { int number, adopted; } fds[32];
static int fd_count, phase = -1, mode, zero, reused = -1, probe, expired;
static int socket_calls, accept_calls, connect_calls, close_calls;
static int local_calls, peer_calls, shutdown_calls, before_fds;
static uint64_t calls, bytes, live, blocks, start_calls, start_bytes, start_live, start_blocks;
static uint64_t measured_calls, measured_bytes;

void *__wrap_sl_rt_alloc(uint64_t size) {
    if (phase == 0) {
        /* A fresh descriptor must be adopted before allocating its Result. */
        for (int i = 0; i < fd_count; ++i) assert(fds[i].adopted);
    }
    void *p = __real_sl_rt_alloc(size);
    assert(p);
    size_t i = 0;
    while (i < 256 && allocations[i].p) ++i;
    assert(i < 256);
    allocations[i].p = p; allocations[i].size = size;
    ++calls; bytes += size; live += size; ++blocks;
    /* Both the runtime error slot and errno are poisoned, not just libc errno. */
    assert(sl_rt_io_read(-1, NULL, 0, 0, 0) == -1);
    return p;
}
void __wrap_sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0;
    while (i < 256 && allocations[i].p != p) ++i;
    assert(i < 256 && blocks > 0 && live >= allocations[i].size);
    live -= allocations[i].size; --blocks;
    allocations[i].p = NULL; allocations[i].size = 0;
    __real_sl_rt_free(p);
}
static void own(int fd) {
    assert(fd >= 0 && fd_count < 32);
    for (int i = 0; i < fd_count; ++i) assert(fds[i].number != fd);
    assert(fcntl(fd, F_GETFD) & FD_CLOEXEC);
    assert(fcntl(fd, F_GETFL) & O_NONBLOCK);
    fds[fd_count].number = fd; fds[fd_count].adopted = 0; ++fd_count;
}
int64_t __wrap_sl_rt_fd_adopt(int64_t fd) {
    int i = 0;
    while (i < fd_count && fds[i].number != fd) ++i;
    assert(i < fd_count && !fds[i].adopted);
    fds[i].adopted = 1;
    return __real_sl_rt_fd_adopt(fd);
}
int __wrap_socket(int family, int type, int protocol) {
    if (phase == 0) {
        ++socket_calls;
        if (mode == 1 || mode == 13) { errno = mode == 1 ? EMFILE : ENFILE; return -1; }
    }
    int fd = __real_socket(family, type, protocol);
    if (fd >= 0) {
        if (zero && phase == 0) assert(fd == 0);
        own(fd);
    }
    return fd;
}
int __wrap_pipe2(int *out, int flags) {
    int result = __real_pipe2(out, flags);
    if (!result) {
        if (probe) { assert(out[0] == reused); probe = 0; }
        own(out[0]); own(out[1]);
    }
    return result;
}
int __wrap_close(int fd) {
    int i = 0;
    while (i < fd_count && fds[i].number != fd) ++i;
    assert(i < fd_count);
#ifdef SL_TEST_LEAK_SOCKET
    if (phase == 0) return 0;
#endif
    fds[i] = fds[--fd_count];
    assert(__real_close(fd) == 0);
    if (phase == 0) { ++close_calls; reused = fd; }
    errno = EUCLEAN;
    return 0;
}
int __wrap_bind(int fd, const struct sockaddr *address, socklen_t size) {
    if (phase == 0 && mode == 2) { errno = EADDRINUSE; return -1; }
    return __real_bind(fd, address, size);
}
int __wrap_accept4(int fd, struct sockaddr *address, socklen_t *size, int flags) {
    if (phase == 0) {
        ++accept_calls;
        if (mode == 4 || mode == 5 || mode == 25 || mode == 26 ||
            ((mode == 7 || mode == 8) && accept_calls == 1)) {
            if (mode == 25 || mode == 26) expired = 1;
            errno = mode == 4 || mode == 7 || mode == 25 ? EINTR : EAGAIN;
            return -1;
        }
    }
    int accepted = __real_accept4(fd, address, size, flags);
    if (accepted >= 0) {
        if (zero && phase == 0) assert(accepted == 0);
        own(accepted);
    }
    return accepted;
}
int __wrap_connect(int fd, const struct sockaddr *address, socklen_t size) {
    if (phase == 0) {
        ++connect_calls;
        if (mode == 10) { errno = EINTR; return -1; }
    }
    return __real_connect(fd, address, size);
}
int __wrap_getsockname(int fd, struct sockaddr *address, socklen_t *size) {
    if (phase == 0) {
        ++local_calls;
        if (mode == 15) { errno = EIO; return -1; }
    }
    return __real_getsockname(fd, address, size);
}
int __wrap_getpeername(int fd, struct sockaddr *address, socklen_t *size) {
    if (phase == 0) {
        ++peer_calls;
        if (mode == 17) { errno = ENOTCONN; return -1; }
    }
    return __real_getpeername(fd, address, size);
}
int __wrap_shutdown(int fd, int how) {
    if (phase == 0) {
        ++shutdown_calls;
        if (mode == 19) { errno = EIO; return -1; }
    }
    return __real_shutdown(fd, how);
}
/* Time advances at the failed accept, not through a scheduling-dependent sleep. */
int __wrap_clock_gettime(clockid_t clock, struct timespec *time) {
    if (phase == 0 && clock == CLOCK_MONOTONIC && (mode == 25 || mode == 26)) {
        time->tv_sec = expired ? 1002 : 1000;
        time->tv_nsec = 0;
        return 0;
    }
    return __real_clock_gettime(clock, time);
}
int64_t sl_test_tcp_errno(void) {
    switch (mode) {
        case 1: return EMFILE;
        case 2: return EADDRINUSE;
        case 4: case 10: return EINTR;
        case 5: return EAGAIN;
        case 13: return ENFILE;
        case 15: case 19: return EIO;
        case 17: return ENOTCONN;
        default: return 0;
    }
}
void sl_test_tcp_stage(int64_t number) {
    if (number == 0) {
        assert(phase == -1 && !probe);
        /* Setup keeps stdin occupied, so each factory itself must acquire fd0. */
        if (zero) assert(__real_close(0) == 0);
        phase = 0; reused = -1; expired = 0;
        socket_calls = accept_calls = connect_calls = close_calls = 0;
        local_calls = peer_calls = shutdown_calls = 0;
        start_calls = calls; start_bytes = bytes;
        start_live = live; start_blocks = blocks; before_fds = fd_count;
#ifdef SL_TEST_EXTRA_ALLOCATION
        void *extra = __wrap_sl_rt_alloc(1); __wrap_sl_rt_free(extra);
#endif
    } else {
        assert(number == 1 && phase == 0);
        phase = -1;
        measured_calls = calls - start_calls; measured_bytes = bytes - start_bytes;
        assert(live == start_live && blocks == start_blocks && fd_count == before_fds);
        assert(socket_calls == (mode == 0 || mode == 1 || mode == 2 || mode == 9 || mode == 10 || mode == 13));
        assert(connect_calls == (mode == 9 || mode == 10));
        int accepts = mode == 7 || mode == 8 ? 2 : (mode >= 3 && mode <= 6) || mode == 25 || mode == 26 ? 1 : 0;
        assert(accept_calls == accepts);
        assert(close_calls == (mode == 0 || mode == 2 || mode == 3 || (mode >= 6 && mode <= 10)));
        assert(local_calls == (mode == 14 || mode == 15 || mode == 22));
        assert(peer_calls == (mode == 9 || mode == 16 || mode == 17 || mode == 22));
        assert(shutdown_calls == (mode == 18 || mode == 19));
        probe = reused >= 0;
    }
}
int main(void) {
    static const char *names[] = {"listen", "listen-socket-error", "listen-bind-error",
        "accept", "accept-EINTR", "accept-EAGAIN", "wait-accept", "wait-accept-EINTR",
        "wait-accept-race", "connect", "connect-EINTR", "connect-expired", "connect-cancelled",
        "connect-resource", "local", "local-error", "peer", "peer-error", "shutdown",
        "shutdown-error", "connect-invalid", "listen-invalid", "ipv6-queries",
        "wait-accept-expired", "wait-accept-cancelled",
        "wait-EINTR-expired", "wait-race-expired"};
    static const uint64_t expected_calls[27] = {
        5,6,6,1,2,2,3,6,6,5,6,6,6,6,6,5,6,5,1,2,2,2,12,4,4,7,7};
    static const uint64_t expected_bytes[27] = {
        184,216,216,16,48,48,48,112,112,184,216,216,216,216,192,192,192,192,
        16,48,48,48,416,96,96,160,160};
    int saved = fcntl(0, F_DUPFD_CLOEXEC, 3);
    assert(saved >= 0);
    puts("operation,allocations,requested_bytes");
    for (zero = 0; zero < 2; ++zero) {
        for (mode = 0; mode < 27; ++mode) {
            if (zero) assert(dup2(saved, 0) == 0);
            assert(phase == -1 && !probe && !live && !blocks && !fd_count);
            assert(answer(mode) == 42);
            assert(phase == -1 && !probe && !live && !blocks && !fd_count);
            if (measured_calls != expected_calls[mode] || measured_bytes != expected_bytes[mode])
                fprintf(stderr, "TCP cost mismatch %s: actual=%" PRIu64 "/%" PRIu64 " expected=%" PRIu64 "/%" PRIu64 "\n",
                        names[mode], measured_calls, measured_bytes, expected_calls[mode], expected_bytes[mode]);
            assert(measured_calls == expected_calls[mode] && measured_bytes == expected_bytes[mode]);
            if (!zero) printf("%s,%" PRIu64 ",%" PRIu64 "\n", names[mode], measured_calls, measured_bytes);
        }
    }
    assert(dup2(saved, 0) == 0 && __real_close(saved) == 0);
    return 0;
}
