#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <arpa/inet.h>
#include <assert.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netdb.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern int64_t sl_rt_net_resolve(const char *, int64_t, int64_t, uint64_t *,
                               int64_t, int64_t *, int64_t, int64_t, int64_t, int64_t);
extern int64_t sl_rt_last_error(void);
extern int64_t sl_rt_net_resolver_reap(int64_t, int64_t, int64_t);
extern int64_t sl_rt_net_resolve_kind(int64_t);
extern int __real_poll(struct pollfd *, nfds_t, int);
extern pid_t __real_fork(void);
extern pid_t __real_waitpid(pid_t, int *, int);
extern int __real_kill(pid_t, int);
extern ssize_t __real_write(int, const void *, size_t);
extern long __real_syscall(long, ...);
extern DIR *__real_opendir(const char *);

enum Mode { NORMAL, HANG, SYSTEM_ERROR, AGAIN_ERROR, TOO_MANY, EMPTY,
            CRASH, SHORT_FRAME, BAD_FRAME, LONG_FRAME, PROC_FALLBACK, NO_CLOSE,
            HANG_AFTER_FRAME, POLL_INTERRUPTED };
static enum Mode mode;
static int hold_reap, fail_fork, launches, kills, application_fd;
static pid_t parent_pid, last_child;
static struct addrinfo nodes[65];
static struct sockaddr_storage addresses[65];
static uint64_t output[320];
static int64_t cause[2];

static int64_t now(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_MONOTONIC, &time) == 0);
    return (int64_t)time.tv_sec * INT64_C(1000000000) + time.tv_nsec;
}

pid_t __wrap_fork(void) {
    ++launches;
    if (fail_fork) { errno = EAGAIN; return -1; }
    pid_t child = __real_fork();
    if (child > 0) last_child = child;
    return child;
}

pid_t __wrap_waitpid(pid_t pid, int *status, int flags) {
    assert(flags == WNOHANG);
    assert(pid > 0);
    if (hold_reap) return 0;
    return __real_waitpid(pid, status, flags);
}

int __wrap_kill(pid_t pid, int signal_number) {
    assert(pid == last_child && pid > 0 && signal_number == SIGKILL);
    ++kills;
    return __real_kill(pid, signal_number);
}

long __wrap_syscall(long number, ...) {
#ifdef SYS_close_range
    assert(number == SYS_close_range);
    va_list arguments;
    va_start(arguments, number);
    unsigned int first = va_arg(arguments, unsigned int);
    unsigned int last = va_arg(arguments, unsigned int);
    unsigned int flags = va_arg(arguments, unsigned int);
    va_end(arguments);
    if (mode == PROC_FALLBACK || mode == NO_CLOSE) { errno = ENOSYS; return -1; }
    return __real_syscall(number, first, last, flags);
#else
    (void)number;
    assert(!"unexpected syscall");
    return -1;
#endif
}

int __wrap_poll(struct pollfd *sources, nfds_t count, int timeout) {
    if (mode == POLL_INTERRUPTED && getpid() == parent_pid) { errno = EINTR; return -1; }
    return __real_poll(sources, count, timeout);
}

/* Fortified headers may select this checked entry under ASan. Keep its
 * bounds guarantee while exercising the same injected interruption. */
int __wrap___poll_chk(struct pollfd *sources, nfds_t count, int timeout, size_t bytes) {
    assert(count <= bytes / sizeof(*sources));
    return __wrap_poll(sources, count, timeout);
}

DIR *__wrap_opendir(const char *path) {
    if (mode == NO_CLOSE && getpid() != parent_pid) { errno = EACCES; return NULL; }
    return __real_opendir(path);
}

ssize_t __wrap_write(int fd, const void *bytes, size_t count) {
    if (getpid() != parent_pid && fd == 3 && count == 326 * sizeof(uint64_t)) {
        if (mode == SHORT_FRAME) return __real_write(fd, bytes, 17);
        if (mode == LONG_FRAME) {
            unsigned char changed[326 * sizeof(uint64_t) + 1];
            memcpy(changed, bytes, count);
            changed[count] = 0;
            return __real_write(fd, changed, sizeof(changed));
        }
        if (mode == HANG_AFTER_FRAME) {
            assert(__real_write(fd, bytes, count) == (ssize_t)count);
            for (;;) pause();
        }
        if (mode == BAD_FRAME) {
            uint64_t changed[326];
            memcpy(changed, bytes, sizeof(changed));
            changed[0] = 0;
            return __real_write(fd, changed, sizeof(changed));
        }
    }
    return __real_write(fd, bytes, count);
}

int __wrap_getaddrinfo(const char *host, const char *service,
                       const struct addrinfo *hints, struct addrinfo **result) {
    assert(strcmp(host, "unit.test") == 0);
    assert(hints->ai_family == AF_UNSPEC && hints->ai_socktype == SOCK_STREAM);
    assert(hints->ai_protocol == IPPROTO_TCP && hints->ai_flags == AI_NUMERICSERV);
    assert(strcmp(service, "8080") == 0);
    assert(fcntl(application_fd, F_GETFD) < 0 && errno == EBADF);
    assert(fcntl(0, F_GETFD) < 0 && errno == EBADF);
    assert(fcntl(1, F_GETFD) < 0 && errno == EBADF);
    assert(fcntl(2, F_GETFD) < 0 && errno == EBADF);
    if (mode == HANG) for (;;) pause();
    if (mode == CRASH) _exit(33);
    *result = nodes;
    if (mode == SYSTEM_ERROR) { errno = EACCES; return EAI_SYSTEM; }
    if (mode == AGAIN_ERROR) { errno = EACCES; return EAI_AGAIN; }
    if (mode == EMPTY) { *result = NULL; return 0; }
    memset(nodes, 0, sizeof(nodes));
    memset(addresses, 0, sizeof(addresses));
    int count = mode == TOO_MANY ? 65 : 3;
    for (int i = 0; i < count; ++i) {
        nodes[i].ai_next = i + 1 == count ? NULL : &nodes[i + 1];
        nodes[i].ai_socktype = SOCK_STREAM;
        nodes[i].ai_protocol = IPPROTO_TCP;
        nodes[i].ai_addr = (struct sockaddr *)&addresses[i];
        if (count == 3 && i == 2) {
            struct sockaddr_in6 *address = (struct sockaddr_in6 *)&addresses[i];
            nodes[i].ai_family = address->sin6_family = AF_INET6;
            nodes[i].ai_addrlen = sizeof(*address);
            address->sin6_port = htons(8080);
            address->sin6_scope_id = 7;
            address->sin6_addr.s6_addr[15] = 1;
        } else {
            struct sockaddr_in *address = (struct sockaddr_in *)&addresses[i];
            nodes[i].ai_family = address->sin_family = AF_INET;
            nodes[i].ai_addrlen = sizeof(*address);
            address->sin_port = htons(8080);
            address->sin_addr.s_addr = htonl(UINT32_C(0x7f000001) + (count == 65 ? i : 0));
        }
    }
    errno = EDOM;
    return 0;
}

void __wrap_freeaddrinfo(struct addrinfo *value) {
    assert(!value || value == nodes);
    errno = E2BIG;
}

static int descriptors(void) {
    DIR *directory = opendir("/proc/self/fd");
    assert(directory);
    int count = 0;
    for (struct dirent *entry; (entry = readdir(directory)); )
        if (entry->d_name[0] != '.') ++count;
    closedir(directory);
    return count;
}

static void seed(void) {
    for (int i = 0; i < 320; ++i) output[i] = UINT64_C(0xdeadbeef);
    cause[0] = 111;
    cause[1] = 222;
}

static void unchanged(void) {
    for (int i = 0; i < 320; ++i) assert(output[i] == UINT64_C(0xdeadbeef));
    assert(cause[0] == 111 && cause[1] == 222);
}

static int64_t resolve(int64_t cancellation, int64_t enabled, int64_t deadline) {
    sigset_t before, after;
    struct sigaction action_before, action_after;
    assert(sigprocmask(SIG_SETMASK, NULL, &before) == 0);
    assert(sigaction(SIGCHLD, NULL, &action_before) == 0);
    int64_t value = sl_rt_net_resolve("unit.test", 9, 8080, output, 320, cause, 2,
                                     cancellation, enabled, deadline);
    assert(sigprocmask(SIG_SETMASK, NULL, &after) == 0);
    assert(sigaction(SIGCHLD, NULL, &action_after) == 0);
    for (int signal_number = 1; signal_number < NSIG; ++signal_number)
        assert(sigismember(&before, signal_number) == sigismember(&after, signal_number));
    assert(action_before.sa_handler == action_after.sa_handler);
    assert(action_before.sa_flags == action_after.sa_flags);
    return value;
}

static void success(void) {
    mode = NORMAL;
    seed();
    assert(resolve(0, 0, now() + INT64_C(2000000000)) == 2);
    assert(sl_rt_last_error() == 0);
    assert(output[0] == 4 && output[1] == 0 && output[2] == UINT32_C(0x7f000001));
    assert(output[3] == 0 && output[4] == 8080);
    assert(output[5] == 6 && output[6] == 0 && output[7] == 1);
    assert(output[8] == 7 && output[9] == 8080);
    for (int i = 10; i < 320; ++i) assert(output[i] == UINT64_C(0xdeadbeef));
    assert(cause[0] == 111 && cause[1] == 222);
}

int main(void) {
    parent_pid = getpid();
    int pair[2];
    assert(pipe2(pair, O_CLOEXEC | O_NONBLOCK) == 0);
    application_fd = fcntl(pair[0], F_DUPFD_CLOEXEC, 20);
    assert(application_fd >= 20);
    close(pair[0]); close(pair[1]);
    int baseline = descriptors();
    success();
    mode = PROC_FALLBACK;
    seed();
    assert(resolve(0, 0, now() + INT64_C(2000000000)) == 2);
    mode = NO_CLOSE;
    seed();
    assert(resolve(0, 0, now() + INT64_C(2000000000)) == -1);
    assert(sl_rt_last_error() == EACCES);
    unchanged();

    for (int failure = SYSTEM_ERROR; failure <= EMPTY; ++failure) {
        mode = (enum Mode)failure;
        seed();
        int64_t value = resolve(0, 0, now() + INT64_C(2000000000));
        assert(value == (mode == TOO_MANY ? -5 : -4));
        assert(sl_rt_last_error() == 0);
        for (int i = 0; i < 320; ++i) assert(output[i] == UINT64_C(0xdeadbeef));
        if (mode == SYSTEM_ERROR) assert(cause[0] == EAI_SYSTEM && cause[1] == EACCES);
        if (mode == AGAIN_ERROR) assert(cause[0] == EAI_AGAIN && cause[1] == 0);
        if (mode == EMPTY) assert(cause[0] == EAI_NONAME && cause[1] == 0);
        if (mode == TOO_MANY) assert(cause[0] == 111 && cause[1] == 222);
    }
    for (int failure = CRASH; failure <= LONG_FRAME; ++failure) {
        mode = (enum Mode)failure;
        seed();
        assert(resolve(0, 0, now() + INT64_C(2000000000)) == -1);
        assert(sl_rt_last_error() == EIO);
        unchanged();
    }

    success();
    int before = launches;
    seed();
    assert(resolve(0, 0, 0) == -3 && sl_rt_last_error() == 0);
    unchanged();
    assert(launches == before);
    assert(resolve(0, 0, -2) == -1 && sl_rt_last_error() == EINVAL);
    unchanged();
    assert(sl_rt_net_resolve("a\0b", 3, 8080, output, 320, cause, 2, 0, 0, -1) == -1);
    assert(sl_rt_last_error() == EINVAL && launches == before);
    unchanged();
    assert(sl_rt_net_resolve("unit.test", 9, 65536, output, 320, cause, 2, 0, 0, -1) == -1);
    assert(sl_rt_last_error() == EINVAL && launches == before);
    unchanged();
    assert(pipe2(pair, O_CLOEXEC | O_NONBLOCK) == 0);
    assert(resolve(pair[1], 1, -1) == -1 && sl_rt_last_error() == EINVAL);
    assert(launches == before);
    close(pair[1]);
    assert(resolve(pair[0], 1, 0) == -2 && sl_rt_last_error() == 0);
    assert(launches == before);
    close(pair[0]);
    unchanged();

    /* Full bytes without EOF do not constitute a complete helper reply. */
    mode = HANG_AFTER_FRAME;
    seed();
    assert(resolve(0, 0, now() + INT64_C(30000000)) == -3);
    assert(sl_rt_last_error() == 0);
    unchanged();
    /* Interrupted cancellation polling must still consult the clock. */
    assert(pipe2(pair, O_CLOEXEC | O_NONBLOCK) == 0);
    mode = POLL_INTERRUPTED;
    seed();
    before = launches;
    int64_t interrupted = resolve(pair[0], 1, now() + INT64_C(30000000));
    if (interrupted != -3)
        fprintf(stderr, "interrupted resolver result=%lld native=%lld launches=%d before=%d\n",
                (long long)interrupted, (long long)sl_rt_last_error(), launches, before);
    assert(interrupted == -3);
    assert(sl_rt_last_error() == 0 && launches == before);
    unchanged();
    close(pair[0]); close(pair[1]);
    success();
    int saved_stdin = fcntl(0, F_DUPFD_CLOEXEC, 30);
    assert(saved_stdin >= 30);
    close(0);
    success();
    assert(fcntl(0, F_GETFD) < 0 && errno == EBADF);
    assert(dup2(saved_stdin, 0) == 0);
    close(saved_stdin);
    errno = EDOM;
    int64_t previous_error = sl_rt_last_error();
    assert(sl_rt_net_resolve_kind(EAI_SYSTEM) == 4);
    assert(sl_rt_net_resolve_kind(EAI_AGAIN) == 2);
    assert(sl_rt_net_resolve_kind(EAI_NONAME) == 1);
    assert(sl_rt_net_resolve_kind(EAI_MEMORY) == 3);
    assert(sl_rt_net_resolve_kind(INT_MAX) == 0);
    assert(errno == EDOM && sl_rt_last_error() == previous_error);

    mode = HANG;
    hold_reap = 1;
    seed();
    int64_t started = now();
    assert(resolve(0, 0, started + INT64_C(30000000)) == -3);
    assert(now() - started < INT64_C(2000000000));
    assert(sl_rt_last_error() == 0);
    unchanged();
    before = launches;
    assert(resolve(0, 0, now() + INT64_C(30000000)) == -3);
    assert(launches == before);
    unchanged();
    assert(sl_rt_net_resolver_reap(0, 0, now() + INT64_C(30000000)) == -3);
    assert(sl_rt_last_error() == 0 && launches == before);
    /* A forked application does not inherit ownership of that pending PID. */
    pid_t application = __real_fork();
    assert(application >= 0);
    if (!application) {
        parent_pid = getpid();
        success();
        /* This application-fork fixture owns its inherited test FD, unlike
         * the resolver child which closes everything before lookup. */
        hold_reap = 0;
        assert(sl_rt_net_resolver_reap(0, 0, now() + INT64_C(2000000000)) == 0);
        close(application_fd);
        close(0); close(1); close(2);
        _exit(0);
    }
    int child_status;
    assert(__real_waitpid(application, &child_status, 0) == application);
    assert(WIFEXITED(child_status) && WEXITSTATUS(child_status) == 0);
    hold_reap = 0;
    success();

    assert(pipe2(pair, O_CLOEXEC | O_NONBLOCK) == 0);
    pid_t canceller = __real_fork();
    assert(canceller >= 0);
    if (!canceller) {
        close(pair[0]);
        usleep(30000);
        close(pair[1]);
        close(application_fd);
        close(0); close(1); close(2);
        _exit(0);
    }
    close(pair[1]);
    mode = HANG;
    seed();
    assert(resolve(pair[0], 1, now() + INT64_C(2000000000)) == -2);
    assert(sl_rt_last_error() == 0);
    unchanged();
    close(pair[0]);
    assert(__real_waitpid(canceller, &child_status, 0) == canceller);
    assert(WIFEXITED(child_status) && WEXITSTATUS(child_status) == 0);

    success();
    fail_fork = 1;
    seed();
    assert(resolve(0, 0, now() + INT64_C(2000000000)) == -1);
    assert(sl_rt_last_error() == EAGAIN);
    unchanged();
    fail_fork = 0;
    struct sigaction action = {0}, previous;
    action.sa_handler = SIG_IGN;
    sigemptyset(&action.sa_mask);
    assert(sigaction(SIGCHLD, &action, &previous) == 0);
    before = launches;
    assert(resolve(0, 0, -1) == -1 && sl_rt_last_error() == ENOTSUP);
    assert(launches == before);
    assert(sigaction(SIGCHLD, &previous, NULL) == 0);
    success();
    /* Only the runtime drain may collect its final helper; this test no longer
     * hides missing idle cleanup by manually reaping that child. */
    before = launches;
    assert(sl_rt_net_resolver_reap(0, 0, now() + INT64_C(2000000000)) == 0);
    assert(launches == before && sl_rt_last_error() == 0);
    assert(__real_waitpid(-1, &child_status, WNOHANG) == -1 && errno == ECHILD);
    assert(descriptors() == baseline);
    assert(fcntl(application_fd, F_GETFD) >= 0);
    close(application_fd);
    assert(kills > 0);
    puts("net-resolver: lifecycle, bounded admission, cancellation, errors, IPC and FD checks ok");
    assert(fflush(stdout) == 0);
    close(0); close(1); close(2);
    return 0;
}
