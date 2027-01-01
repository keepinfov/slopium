#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#ifdef NDEBUG
#error "dial oracle requires assertions"
#endif
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <netdb.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/socket.h>
#include <unistd.h>

extern int64_t answer(int64_t) __asm__("sl_fn_6d61696e3a616e73776572");
extern void *__real_sl_rt_alloc(uint64_t);
extern void __real_sl_rt_free(void *);
extern int64_t __real_sl_rt_fd_adopt(int64_t);
extern int __real_close(int);

static struct { void *p; uint64_t size; } allocations[512];
static uint64_t calls, bytes, live, blocks, start_calls, start_bytes, start_live, start_blocks;
static int phase = -1, mode, zero, resolve_calls, connect_calls, new_fd = -1, adopted;
static int closed, last_closed = -1, observed, cancellation_fd = -1;
static int64_t error_slot;

void *__wrap_sl_rt_alloc(uint64_t size) {
    assert(new_fd < 0 || adopted);
    void *p = __real_sl_rt_alloc(size);
    assert(p);
    size_t i = 0;
    while (i < 512 && allocations[i].p) ++i;
    assert(i < 512);
    allocations[i].p = p; allocations[i].size = size;
    ++calls; bytes += size; live += size; ++blocks;
    error_slot = EUCLEAN; errno = EUCLEAN;
    return p;
}
void __wrap_sl_rt_free(void *p) {
    if (!p) return;
    size_t i = 0;
    while (i < 512 && allocations[i].p != p) ++i;
    assert(i < 512 && live >= allocations[i].size && blocks);
    live -= allocations[i].size; --blocks;
    allocations[i].p = NULL; allocations[i].size = 0;
    __real_sl_rt_free(p);
    error_slot = EUCLEAN; errno = EUCLEAN;
}
int64_t __wrap_sl_rt_last_error(void) { return error_slot; }
int64_t __wrap_sl_rt_fd_adopt(int64_t fd) {
    if (phase == 0) { assert(new_fd == fd && !adopted); adopted = 1; }
    return __real_sl_rt_fd_adopt(fd);
}
int __wrap_close(int fd) {
    if (phase == 0) {
        assert(fd == new_fd && fd != cancellation_fd);
        assert(__real_close(fd) == 0);
        new_fd = -1; adopted = 0; last_closed = fd; ++closed;
        error_slot = EUCLEAN; errno = EUCLEAN;
        return 0;
    }
    return __real_close(fd);
}
static void budget(int64_t cancel, int64_t enabled, int64_t deadline) {
    assert(phase == 0);
    assert(enabled == (mode != 25));
    if (enabled) {
        assert(cancel >= 0 && fcntl((int)cancel, F_GETFD) >= 0);
        if (cancellation_fd < 0) cancellation_fd = (int)cancel;
        assert(cancel == cancellation_fd);
    } else assert(cancel == 0);
    assert(deadline == (mode == 20 ? -1 : mode == 13 ? 0 : INT64_C(1001000000000)));
}
static int64_t native_failure(int code) { error_slot = code; errno = code; return -1; }
int64_t __wrap_sl_rt_net_resolve(const char *host, int64_t length, int64_t port,
    uint64_t *words, int64_t count, int64_t *cause, int64_t causes,
    int64_t cancel, int64_t enabled, int64_t deadline) {
    budget(cancel, enabled, deadline);
    assert(++resolve_calls == 1 && connect_calls == 0);
    assert(length == 9 && host && port == 8080 && count == 320 && causes == 2);
    assert(host[0] == 'd' && host[8] == 't');
    if (mode == 3 || mode == 4 || mode == 5) {
        cause[0] = mode == 3 ? EAI_NONAME : mode == 4 ? EAI_SYSTEM : EAI_AGAIN;
        cause[1] = mode == 4 ? EBADMSG : 0;
        error_slot = EUCLEAN; errno = EUCLEAN;
        return -4;
    }
    if (mode == 6) return -5;
    if (mode == 7) return -2;
    if (mode == 8 || mode == 13) return -3;
    if (mode == 9 || mode == 26) return native_failure(mode == 9 ? EIO : ENOMEM);
    int endpoints = mode == 21 || mode == 29 ? 64 : 3;
    for (int i = 0; i < endpoints; ++i) {
        words[i * 5] = i % 2 ? 6 : 4;
        words[i * 5 + 1] = 0;
        words[i * 5 + 2] = i % 2 ? (uint64_t)i + 1 : UINT64_C(0x7f000001) + (uint64_t)i;
        words[i * 5 + 3] = 0;
        words[i * 5 + 4] = 8080;
    }
    error_slot = 0;
    return endpoints;
}
int64_t __wrap_sl_rt_net_connect(const uint64_t *words, int64_t count,
    int64_t cancel, int64_t enabled, int64_t deadline) {
    budget(cancel, enabled, deadline);
    int index = connect_calls++;
    assert(resolve_calls == 1 && count == 5 && new_fd < 0);
    assert(words[0] == (index % 2 ? 6 : 4) && words[1] == 0 && words[3] == 0 && words[4] == 8080);
    assert(words[2] == (index % 2 ? (uint64_t)index + 1 : UINT64_C(0x7f000001) + (uint64_t)index));
    if (mode == 14 && index == 1) return -2;
    if (mode == 15 && index == 1) return -3;
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    assert(fd >= 0);
    if (zero) assert(fd == 0);
    if (last_closed >= 0) assert(fd == last_closed);
    new_fd = fd; adopted = 0;
    int failure = 0;
    if (mode == 2) failure = index == 2 ? EHOSTUNREACH : index == 1 ? ENETUNREACH : ECONNREFUSED;
    else if (mode == 21) failure = index == 63 ? ECONNREFUSED : EHOSTUNREACH;
    else if (mode == 16) failure = EMFILE;
    else if (mode == 17) failure = EINTR;
    else if (mode == 18) failure = EINVAL;
    else if (mode == 19) failure = ETIMEDOUT;
    else if (mode == 29 && index < 63) failure = EHOSTUNREACH;
    else if (index == 0 && (mode == 1 || mode == 14 || mode == 15 || mode == 20)) failure = ECONNREFUSED;
    else if (index == 0 && mode == 22) failure = ECONNRESET;
    else if (index == 0 && mode == 23) failure = EPIPE;
    else if (index == 0 && mode == 24) failure = EAGAIN;
    if (failure) { assert(__wrap_close(fd) == 0); return native_failure(failure); }
    error_slot = 0;
    return fd;
}
static int successful(void) {
    return mode == 0 || mode == 1 || mode == 20 || (mode >= 22 && mode <= 25) || mode == 29;
}
void sl_test_dial_success(void) {
    assert(phase == 0 && successful() && new_fd >= 0 && adopted);
    assert(++observed == 1);
}
void sl_test_dial_error(int64_t domain, int64_t kind, int64_t resolver, int64_t system) {
    assert(phase == 0 && !successful() && new_fd < 0 && ++observed == 1);
    int expected_domain = 1, expected_kind = 0, expected_resolver = 0, expected_system = 0;
    switch (mode) {
        case 2: expected_domain = 2; expected_kind = 9; expected_system = EHOSTUNREACH; break;
        case 3: expected_kind = 2; expected_resolver = EAI_NONAME; break;
        case 4: expected_kind = 5; expected_resolver = EAI_SYSTEM; expected_system = EBADMSG; break;
        case 5: expected_kind = 3; expected_resolver = EAI_AGAIN; break;
        case 6: case 26: expected_kind = 4; expected_system = mode == 26 ? ENOMEM : 0; break;
        case 7: expected_kind = 7; break;
        case 8: case 13: expected_kind = 6; break;
        case 9: expected_kind = 5; expected_system = EIO; break;
        case 11: case 12: case 28: expected_kind = 1; break;
        case 10: case 27: expected_domain = 2; expected_kind = 7; break;
        case 14: expected_domain = 2; expected_kind = 4; break;
        case 15: expected_domain = 2; expected_kind = 3; break;
        case 16: expected_domain = 2; expected_kind = 8; expected_system = EMFILE; break;
        case 17: expected_domain = 2; expected_kind = 2; expected_system = EINTR; break;
        case 18: expected_domain = 2; expected_kind = 7; expected_system = EINVAL; break;
        case 19: expected_domain = 2; expected_kind = 3; expected_system = ETIMEDOUT; break;
        case 21: expected_domain = 2; expected_kind = 9; expected_system = ECONNREFUSED; break;
        default: assert(!"unexpected failure mode");
    }
    assert(domain == expected_domain && kind == expected_kind);
    assert(resolver == expected_resolver && system == expected_system);
}
void sl_test_dial_stage(int64_t next) {
    if (next == 0) {
        assert(phase == -1 && new_fd < 0);
        if (zero) assert(__real_close(0) == 0);
        phase = 0; resolve_calls = connect_calls = closed = observed = 0;
        last_closed = cancellation_fd = -1;
        start_calls = calls; start_bytes = bytes; start_live = live; start_blocks = blocks;
    } else {
        assert(next == 1 && phase == 0 && observed == 1 && new_fd < 0);
        static const uint64_t expected_calls[30] = {28, 34, 42, 15, 15, 15, 15, 15, 15, 15, 3, 4, 4, 15, 36, 36, 30, 30, 30, 30, 34, 534, 34, 34, 34, 28, 15, 3, 4, 532};
        static const uint64_t expected_bytes[30] = {8728, 8944, 9208, 8360, 8360, 8360, 8360, 8360, 8360, 8360, 64, 72, 72, 8360, 8992, 8992, 8776, 8776, 8776, 8776, 8944, 25792, 8944, 8944, 8944, 8728, 8360, 64, 72, 25744};
        assert(calls - start_calls == expected_calls[mode]);
        assert(bytes - start_bytes == expected_bytes[mode]);
        assert(live == start_live && blocks == start_blocks);
        if (cancellation_fd >= 0) assert(fcntl(cancellation_fd, F_GETFD) >= 0);
        int invalid = mode == 10 || mode == 11 || mode == 12 || mode == 27 || mode == 28;
        assert(resolve_calls == !invalid);
        int expected = successful() ? (mode == 29 ? 64 : mode == 0 || mode == 25 ? 1 : 2) :
            mode == 2 ? 3 : mode == 21 ? 64 : mode == 14 || mode == 15 ? 2 :
            mode >= 16 && mode <= 19 ? 1 : 0;
        assert(connect_calls == expected);
        assert(closed == connect_calls - (mode == 14 || mode == 15));
        phase = -1;
        if (!zero) printf("%d,%" PRIu64 ",%" PRIu64 "\n", mode, calls - start_calls, bytes - start_bytes);
    }
}
int main(void) {
    int saved = fcntl(0, F_DUPFD_CLOEXEC, 3);
    assert(saved >= 0);
    puts("case,allocations,requested_bytes");
    for (zero = 0; zero < 2; ++zero) {
        for (mode = 0; mode < 30; ++mode) {
            assert(dup2(saved, 0) == 0 && !live && !blocks && new_fd < 0);
            assert(answer(mode) == 42);
            assert(phase == -1 && !live && !blocks && new_fd < 0);
        }
    }
    assert(dup2(saved, 0) == 0 && __real_close(saved) == 0);
    return 0;
}
