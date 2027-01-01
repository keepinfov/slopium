#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

extern int64_t sl_rt_net_listen(const uint64_t *, int64_t, int64_t, int64_t, int64_t);
extern int64_t sl_rt_net_accept(int64_t);
extern int64_t sl_rt_net_address(int64_t, uint64_t *, int64_t, int64_t);
extern int64_t sl_rt_net_shutdown(int64_t, int64_t);
extern int64_t sl_rt_net_connect(const uint64_t *, int64_t, int64_t, int64_t, int64_t);
extern int64_t sl_rt_last_error(void);
extern int __real_socket(int, int, int);
extern int __real_close(int);
extern int __real_setsockopt(int, int, int, const void *, socklen_t);
extern int __real_bind(int, const struct sockaddr *, socklen_t);
extern int __real_listen(int, int);
extern int __real_accept4(int, struct sockaddr *, socklen_t *, int);
extern int __real_connect(int, const struct sockaddr *, socklen_t);
extern int __real_getsockname(int, struct sockaddr *, socklen_t *);
extern int __real_getpeername(int, struct sockaddr *, socklen_t *);
extern int __real_getsockopt(int, int, int, void *, socklen_t *);
extern int __real_shutdown(int, int);
extern int __real_poll(struct pollfd *, nfds_t, int);
extern int __real_clock_gettime(clockid_t, struct timespec *);

enum Call { NONE, SOCKET, OPTION, BIND, LISTEN, ACCEPT, CONNECT, LOCAL, PEER,
            SO_ERROR_CALL, SHUTDOWN, POLL, CLOCK, CALL_COUNT };
enum Hook { NO_HOOK, AFTER_SOCKET, AFTER_CONNECT, AFTER_PEER };
enum Action { NO_ACTION, CANCEL, EXPIRE };
enum Query { VALID, SHORT, BAD_FAMILY, MAPPED };
static enum Call failing;
static enum Hook hook;
static enum Action action;
static enum Query query;
static int occurrence, injected_error, calls[CALL_COUNT], acquired, released;
static int live[4096], writer = -1, expired, forced_clock, force_pending;
static int short_error, socket_error, interrupt_polls, invalid_poll;

static int fail(enum Call call) {
    ++calls[call];
    if (failing == call && calls[call] == occurrence) {
        errno = injected_error;
        return 1;
    }
    return 0;
}

static void transition(enum Hook point) {
    if (hook != point) return;
    if (action == CANCEL) {
        assert(writer >= 0 && __real_close(writer) == 0);
        writer = -1;
    } else if (action == EXPIRE) expired = 1;
    hook = NO_HOOK;
}

static int own(int descriptor) {
    if (descriptor >= 0) {
        assert(descriptor < (int)(sizeof(live) / sizeof(live[0])) && !live[descriptor]);
        live[descriptor] = 1;
        ++acquired;
    }
    return descriptor;
}

int __wrap_socket(int family, int type, int protocol) {
    if (fail(SOCKET)) return -1;
    assert(type == (SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC));
    int descriptor = own(__real_socket(family, type, protocol));
    if (descriptor >= 0) transition(AFTER_SOCKET);
    return descriptor;
}

int __wrap_close(int descriptor) {
    if (descriptor >= 0 && descriptor < (int)(sizeof(live) / sizeof(live[0])) && live[descriptor]) {
        live[descriptor] = 0;
        ++released;
    }
    int status = __real_close(descriptor);
    errno = EUCLEAN; /* Rollback must not replace the error that caused it. */
    return status;
}

int __wrap_setsockopt(int fd, int level, int name, const void *value, socklen_t size) {
    if (fail(OPTION)) return -1;
    return __real_setsockopt(fd, level, name, value, size);
}
int __wrap_bind(int fd, const struct sockaddr *address, socklen_t size) {
    if (fail(BIND)) return -1;
    return __real_bind(fd, address, size);
}
int __wrap_listen(int fd, int backlog) {
    if (fail(LISTEN)) return -1;
    return __real_listen(fd, backlog);
}
int __wrap_accept4(int fd, struct sockaddr *address, socklen_t *size, int flags) {
    if (fail(ACCEPT)) return -1;
    assert(flags == (SOCK_NONBLOCK | SOCK_CLOEXEC));
    return own(__real_accept4(fd, address, size, flags));
}
int __wrap_connect(int fd, const struct sockaddr *address, socklen_t size) {
    if (fail(CONNECT)) return -1;
    int status = __real_connect(fd, address, size);
    transition(AFTER_CONNECT);
    if (force_pending && (status == 0 || errno == EINPROGRESS)) {
        errno = EINPROGRESS;
        return -1;
    }
    return status;
}

static void damage(struct sockaddr *address, socklen_t *size) {
    if (query == SHORT) *size = 1;
    if (query == BAD_FAMILY) address->sa_family = AF_UNIX;
    if (query == MAPPED) {
        struct sockaddr_in6 mapped;
        memset(&mapped, 0, sizeof(mapped));
        mapped.sin6_family = AF_INET6;
        mapped.sin6_addr.s6_addr[10] = 255;
        mapped.sin6_addr.s6_addr[11] = 255;
        mapped.sin6_addr.s6_addr[12] = 127;
        mapped.sin6_addr.s6_addr[15] = 1;
        memcpy(address, &mapped, sizeof(mapped));
        *size = sizeof(mapped);
    }
}
int __wrap_getsockname(int fd, struct sockaddr *address, socklen_t *size) {
    if (fail(LOCAL)) return -1;
    int status = __real_getsockname(fd, address, size);
    if (!status) damage(address, size);
    return status;
}
int __wrap_getpeername(int fd, struct sockaddr *address, socklen_t *size) {
    if (fail(PEER)) return -1;
    int status = __real_getpeername(fd, address, size);
    if (!status) { damage(address, size); transition(AFTER_PEER); }
    return status;
}
int __wrap_getsockopt(int fd, int level, int name, void *value, socklen_t *size) {
    if (fail(SO_ERROR_CALL)) return -1;
    assert(level == SOL_SOCKET && name == SO_ERROR);
    int status = __real_getsockopt(fd, level, name, value, size);
    if (!status) {
        if (short_error) *size = 1;
        if (socket_error) *(int *)value = socket_error;
    }
    return status;
}
int __wrap_shutdown(int fd, int how) {
    if (fail(SHUTDOWN)) return -1;
    return __real_shutdown(fd, how);
}
int __wrap_poll(struct pollfd *sources, nfds_t count, int timeout) {
    if (fail(POLL)) return -1;
    if (count && sources[0].events && interrupt_polls) {
        --interrupt_polls;
        errno = EINTR;
        return -1;
    }
    if (count && sources[0].events && invalid_poll) {
        sources[0].revents = POLLNVAL;
        return 1;
    }
    return __real_poll(sources, count, timeout);
}
/* Preserve fortified poll bounds while sharing the injected interruption. */
int __wrap___poll_chk(struct pollfd *sources, nfds_t count, int timeout, size_t bytes) {
    assert(count <= bytes / sizeof(*sources));
    return __wrap_poll(sources, count, timeout);
}
int __wrap_clock_gettime(clockid_t clock, struct timespec *time) {
    if (fail(CLOCK)) return -1;
    if (forced_clock && clock == CLOCK_MONOTONIC) {
        time->tv_sec = expired ? 1002 : 1000;
        time->tv_nsec = 0;
        return 0;
    }
    return __real_clock_gettime(clock, time);
}

static int descriptors(void) {
    DIR *directory = opendir("/proc/self/fd");
    assert(directory);
    int count = 0;
    struct dirent *entry;
    while ((entry = readdir(directory))) if (entry->d_name[0] != '.') ++count;
    assert(closedir(directory) == 0);
    return count;
}
static void reset(void) {
    memset(calls, 0, sizeof(calls));
    failing = NONE; occurrence = 1; injected_error = ENOBUFS;
    hook = NO_HOOK; action = NO_ACTION; query = VALID;
    forced_clock = expired = force_pending = 0;
    short_error = socket_error = interrupt_polls = invalid_poll = 0;
}
static void arm(enum Call call, int nth, int error) {
    reset(); failing = call; occurrence = nth; injected_error = error;
}
static void rollback(int before_acquire, int before_release, int opens) {
    assert(acquired == before_acquire + opens);
    assert(released == before_release + opens);
}
static void drain(int listener) {
    int descriptor;
    while ((descriptor = __real_accept4(listener, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC)) >= 0)
        assert(__real_close(descriptor) == 0);
    assert(errno == EAGAIN || errno == EWOULDBLOCK);
}

static void listen_failures(uint64_t family) {
    uint64_t endpoint[5] = {family, 0, family == 4 ? UINT64_C(0x7f000001) : 1, 0, 0};
    enum Call cases[] = {SOCKET, OPTION, BIND, LISTEN};
    for (unsigned i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        int repetitions = cases[i] == OPTION ? (family == 6 ? 3 : 2) : 1;
        for (int nth = 1; nth <= repetitions; ++nth) {
            int a = acquired, r = released, fds = descriptors();
            arm(cases[i], nth, ENOBUFS);
            assert(sl_rt_net_listen(endpoint, 5, 16, 1, 1) == -1);
            assert(sl_rt_last_error() == ENOBUFS && calls[cases[i]] == nth);
            rollback(a, r, cases[i] == SOCKET ? 0 : 1);
            assert(descriptors() == fds);
        }
    }
    reset();
}

static void query_failures(int listener, int client) {
    for (int peer = 0; peer <= 1; ++peer) {
        int fd = peer ? client : listener;
        for (int kind = 0; kind <= 3; ++kind) {
            uint64_t output[7] = {71, 72, 73, 74, 75, 76, 77}, previous[7];
            memcpy(previous, output, sizeof(output));
            int a = acquired, r = released;
            arm(peer ? PEER : LOCAL, 1, EACCES);
            if (kind) { failing = NONE; query = (enum Query)kind; }
            assert(sl_rt_net_address(fd, output + 1, 5, peer) == -1);
            int code = kind == 0 ? EACCES : kind == 1 ? EIO : kind == 2 ? EAFNOSUPPORT : EINVAL;
            assert(sl_rt_last_error() == code);
            assert(memcmp(previous, output, sizeof(output)) == 0);
            rollback(a, r, 0);
            assert(fcntl(fd, F_GETFD) >= 0);
        }
    }
    reset();
}

static void connect_failures(int listener, const uint64_t *endpoint) {
    enum Call cases[] = {SOCKET, CONNECT, SO_ERROR_CALL, PEER, POLL, CLOCK};
    for (unsigned i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        int repetitions = cases[i] == CLOCK ? 2 : 1;
        for (int nth = 1; nth <= repetitions; ++nth) {
            int a = acquired, r = released, fds = descriptors();
            int code = cases[i] == CONNECT ? EINTR : EACCES;
            arm(cases[i], nth, code); force_pending = 1; forced_clock = 1;
            assert(sl_rt_net_connect(endpoint, 5, 0, 0, INT64_C(1001000000000)) == -1);
            assert(sl_rt_last_error() == code && calls[cases[i]] == nth);
            rollback(a, r, cases[i] == SOCKET || (cases[i] == CLOCK && nth == 1) ? 0 : 1);
            assert(calls[CONNECT] <= 1 && descriptors() == fds);
            reset(); drain(listener);
        }
    }
    for (int variant = 0; variant < 5; ++variant) {
        int a = acquired, r = released;
        reset(); force_pending = 1;
        if (variant == 0) short_error = 1;
        else if (variant == 1) socket_error = ECONNREFUSED;
        else query = variant == 2 ? SHORT : variant == 3 ? BAD_FAMILY : MAPPED;
        assert(sl_rt_net_connect(endpoint, 5, 0, 0, -1) == -1);
        int expected = variant == 1 ? ECONNREFUSED : EIO;
        assert(sl_rt_last_error() == expected);
        rollback(a, r, 1);
        reset(); drain(listener);
    }
    reset(); force_pending = 1; interrupt_polls = 2;
    int client = (int)sl_rt_net_connect(endpoint, 5, 0, 0, -1);
    assert(client >= 0 && calls[CONNECT] == 1 && interrupt_polls == 0);
    assert(sl_rt_last_error() == 0 && close(client) == 0);
    reset(); drain(listener);
    int a = acquired, r = released;
    force_pending = 1; invalid_poll = 1;
    assert(sl_rt_net_connect(endpoint, 5, 0, 0, -1) == -1 && sl_rt_last_error() == EBADF);
    rollback(a, r, 1);
    reset(); drain(listener);
}

static void policy_failures(int listener, const uint64_t *endpoint) {
    for (int point = AFTER_SOCKET; point <= AFTER_PEER; ++point) {
        for (int policy = CANCEL; policy <= EXPIRE; ++policy) {
            int cancellation[2];
            assert(pipe2(cancellation, O_NONBLOCK | O_CLOEXEC) == 0);
            writer = cancellation[1];
            int a = acquired, r = released, fds = descriptors();
            reset(); hook = (enum Hook)point; action = (enum Action)policy;
            forced_clock = force_pending = 1;
            int64_t result = sl_rt_net_connect(endpoint, 5, cancellation[0], 1, INT64_C(1001000000000));
            assert(result == (policy == CANCEL ? -2 : -3) && sl_rt_last_error() == 0);
            rollback(a, r, 1);
            assert(hook == NO_HOOK && fcntl(cancellation[0], F_GETFD) >= 0);
            assert(descriptors() == fds - (policy == CANCEL));
            if (writer >= 0) assert(close(writer) == 0);
            writer = -1;
            assert(close(cancellation[0]) == 0);
            reset(); drain(listener);
        }
    }
}

int main(void) {
    int baseline = descriptors();
    listen_failures(4); listen_failures(6);
    uint64_t endpoint[5] = {4, 0, UINT64_C(0x7f000001), 0, 0}, local[5];
    int listener = (int)sl_rt_net_listen(endpoint, 5, 128, 0, 0);
    assert(listener >= 0 && sl_rt_net_address(listener, local, 5, 0) == 0);
    int client = (int)sl_rt_net_connect(local, 5, 0, 0, -1);
    assert(client >= 0);
    query_failures(listener, client);
    for (int code = EINTR; code <= EINTR + 1; ++code) {
        int error = code == EINTR ? EINTR : EMFILE;
        arm(ACCEPT, 1, error);
        int a = acquired, r = released;
        assert(sl_rt_net_accept(listener) == -1 && sl_rt_last_error() == error);
        rollback(a, r, 0);
        assert(fcntl(listener, F_GETFD) >= 0);
    }
    arm(SHUTDOWN, 1, EACCES);
    assert(sl_rt_net_shutdown(client, 1) == -1 && sl_rt_last_error() == EACCES);
    assert(fcntl(client, F_GETFD) >= 0);
    reset(); assert(close(client) == 0); drain(listener);
    connect_failures(listener, local);
    policy_failures(listener, local);
    assert(close(listener) == 0);
    assert(acquired == released && descriptors() == baseline);
    puts("TCP faults ok");
    return 0;
}
