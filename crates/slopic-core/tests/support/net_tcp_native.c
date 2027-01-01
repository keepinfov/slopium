#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netinet/in.h>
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
extern int64_t sl_rt_io_write(int64_t, const char *, int64_t, int64_t, int64_t);
extern int64_t sl_rt_io_read(int64_t, uint64_t *, int64_t, int64_t, int64_t);
extern int64_t sl_rt_io_wait(int64_t, int64_t, int64_t, int64_t, int64_t);
extern int __real_close(int);
extern int __real_connect(int, const struct sockaddr *, socklen_t);
static int closed_count, false_connection;

int __wrap_close(int descriptor) {
    ++closed_count;
    int status = __real_close(descriptor);
    errno = EUCLEAN;
    return status;
}

int __wrap_connect(int descriptor, const struct sockaddr *address, socklen_t length) {
    if (false_connection) { errno = EINPROGRESS; return -1; }
    return __real_connect(descriptor, address, length);
}

static int64_t now(void) {
    struct timespec time;
    assert(clock_gettime(CLOCK_MONOTONIC, &time) == 0);
    return (int64_t)time.tv_sec * INT64_C(1000000000) + time.tv_nsec;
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

static void flags(int descriptor) {
    assert((fcntl(descriptor, F_GETFL) & O_NONBLOCK) != 0);
    assert((fcntl(descriptor, F_GETFD) & FD_CLOEXEC) != 0);
}

static void roundtrip(uint64_t family) {
    int baseline = descriptors();
    uint64_t endpoint[5] = {family, 0, family == 4 ? UINT64_C(0x7f000001) : 1, 0, 0};
    int listener = (int)sl_rt_net_listen(endpoint, 5, 8, 0, 0);
    assert(listener >= 0 && sl_rt_last_error() == 0);
    flags(listener);
    assert(sl_rt_net_accept(listener) == -1);
    assert(sl_rt_last_error() == EAGAIN || sl_rt_last_error() == EWOULDBLOCK);
    uint64_t local[5];
    assert(sl_rt_net_address(listener, local, 5, 0) == 0);
    assert(memcmp(local, endpoint, 4 * sizeof(uint64_t)) == 0 && local[4] > 0);
    int before = closed_count;
    assert(sl_rt_net_listen(local, 5, 8, 0, 0) == -1);
    assert(sl_rt_last_error() == EADDRINUSE && closed_count == before + 1);
    int client = (int)sl_rt_net_connect(local, 5, 0, 0, now() + INT64_C(2000000000));
    assert(client >= 0 && sl_rt_last_error() == 0);
    flags(client);
    int accepted = (int)sl_rt_net_accept(listener);
    assert(accepted >= 0 && sl_rt_last_error() == 0);
    flags(accepted);
    uint64_t client_local[5], client_peer[5], accepted_local[5], accepted_peer[5];
    assert(sl_rt_net_address(client, client_local, 5, 0) == 0);
    assert(sl_rt_net_address(client, client_peer, 5, 1) == 0);
    assert(sl_rt_net_address(accepted, accepted_local, 5, 0) == 0);
    assert(sl_rt_net_address(accepted, accepted_peer, 5, 1) == 0);
    assert(memcmp(client_peer, local, sizeof(local)) == 0);
    assert(memcmp(accepted_local, local, sizeof(local)) == 0);
    assert(memcmp(client_local, accepted_peer, sizeof(local)) == 0);
    unsigned char bytes[4] = {0, 255, 13, 10}, readback[4];
    assert(write(client, bytes, sizeof(bytes)) == (ssize_t)sizeof(bytes));
    assert(sl_rt_net_shutdown(client, 1) == 0);
    assert(fcntl(client, F_GETFD) >= 0);
    assert(read(accepted, readback, sizeof(readback)) == (ssize_t)sizeof(readback));
    assert(memcmp(bytes, readback, sizeof(bytes)) == 0);
    assert(read(accepted, readback, sizeof(readback)) == 0);
    assert(sl_rt_net_shutdown(accepted, 2) == 0);
    assert(close(client) == 0 && close(accepted) == 0 && close(listener) == 0);
    assert(descriptors() == baseline);
}

static void validation(void) {
    int baseline = descriptors();
    uint64_t endpoint[5] = {4, 0, UINT64_C(0x7f000001), 0, 1};
    assert(sl_rt_net_listen(NULL, 5, 8, 0, 0) == -1 && sl_rt_last_error() == EINVAL);
    assert(sl_rt_net_listen((const uint64_t *)1, 0, 8, 0, 0) == -1);
    assert(sl_rt_net_listen(endpoint, 5, 0, 0, 0) == -1);
    assert(sl_rt_net_listen(endpoint, 5, INT64_MAX, 0, 0) == -1);
    assert(sl_rt_net_listen(endpoint, 5, 8, 2, 0) == -1);
    endpoint[1] = 1;
    assert(sl_rt_net_listen(endpoint, 5, 8, 0, 0) == -1);
    endpoint[1] = 0; endpoint[2] = UINT64_MAX;
    assert(sl_rt_net_listen(endpoint, 5, 8, 0, 0) == -1);
    endpoint[0] = 6; endpoint[2] = UINT64_C(0xffff7f000001);
    assert(sl_rt_net_listen(endpoint, 5, 8, 0, 0) == -1);
    endpoint[0] = 4; endpoint[2] = UINT64_C(0x7f000001); endpoint[4] = 0;
    assert(sl_rt_net_connect(endpoint, 5, 0, 0, -1) == -1);
    endpoint[4] = 1;
    assert(sl_rt_net_connect(endpoint, 5, 0, 0, 0) == -3 && sl_rt_last_error() == 0);
    int cancellation[2];
    assert(pipe2(cancellation, O_NONBLOCK | O_CLOEXEC) == 0);
    assert(close(cancellation[1]) == 0);
    assert(sl_rt_net_connect(endpoint, 5, cancellation[0], 1, 0) == -2);
    assert(sl_rt_last_error() == 0 && fcntl(cancellation[0], F_GETFD) >= 0);
    assert(sl_rt_net_accept(cancellation[0]) == -1 && sl_rt_last_error() == ENOTSOCK);
    assert(sl_rt_net_shutdown(cancellation[0], 2) == -1 && sl_rt_last_error() == ENOTSOCK);
    uint64_t untouched[5] = {91, 92, 93, 94, 95}, snapshot[5];
    memcpy(snapshot, untouched, sizeof(snapshot));
    assert(sl_rt_net_address(cancellation[0], untouched, 5, 0) == -1);
    assert(memcmp(snapshot, untouched, sizeof(snapshot)) == 0);
    assert(close(cancellation[0]) == 0);
    int before = closed_count;
    false_connection = 1;
    assert(sl_rt_net_connect(endpoint, 5, 0, 0, now() + INT64_C(2000000000)) == -1);
    false_connection = 0;
    assert(sl_rt_last_error() == ENOTCONN && closed_count == before + 1);
    assert(descriptors() == baseline);
}

static void reuse_and_zero(void) {
    int baseline = descriptors();
    uint64_t endpoint[5] = {4, 0, UINT64_C(0x7f000001), 0, 0}, local[5];
    int first = (int)sl_rt_net_listen(endpoint, 5, 8, 1, 1);
    assert(first >= 0);
    assert(sl_rt_net_address(first, local, 5, 0) == 0);
    int second = (int)sl_rt_net_listen(local, 5, 8, 1, 1);
    assert(second >= 0);
    assert(close(first) == 0 && close(second) == 0);
    int saved = fcntl(0, F_DUPFD_CLOEXEC, 3);
    assert(saved >= 0 && close(0) == 0);
    int zero = (int)sl_rt_net_listen(endpoint, 5, 8, 0, 0);
    assert(zero == 0);
    assert(close(zero) == 0 && dup2(saved, 0) == 0 && close(saved) == 0);
    assert(descriptors() == baseline);
}

static void backpressure_and_reset(void) {
    int baseline = descriptors();
    uint64_t endpoint[5] = {4, 0, UINT64_C(0x7f000001), 0, 0}, local[5];
    int listener = (int)sl_rt_net_listen(endpoint, 5, 8, 0, 0);
    assert(listener >= 0 && sl_rt_net_address(listener, local, 5, 0) == 0);
    int64_t deadline = now() + INT64_C(5000000000);
    int client = (int)sl_rt_net_connect(local, 5, 0, 0, deadline);
    assert(client >= 0);
    int server = (int)sl_rt_net_accept(listener);
    assert(server >= 0);
    int small = 4096;
    assert(setsockopt(client, SOL_SOCKET, SO_SNDBUF, &small, sizeof(small)) == 0);
    char payload[65536];
    memset(payload, 0xa5, sizeof(payload));
    int64_t sent = 0;
    int blocked = 0, partial = 0;
    for (int attempt = 0; attempt < 256; ++attempt) {
        int64_t count = sl_rt_io_write(client, payload, sizeof(payload), 0, sizeof(payload));
        if (count < 0) {
            assert(sl_rt_last_error() == EAGAIN || sl_rt_last_error() == EWOULDBLOCK);
            blocked = 1;
            break;
        }
        assert(count > 0 && count <= (int64_t)sizeof(payload));
        partial |= count < (int64_t)sizeof(payload);
        sent += count;
    }
    assert(blocked && partial && sent > 0);
    assert(sl_rt_net_shutdown(client, 1) == 0);
    uint64_t words[8192];
    int64_t received = 0;
    for (;;) {
        int64_t count = sl_rt_io_read(server, words, 8192, 0, sizeof(words));
        if (count < 0) {
            assert(sl_rt_last_error() == EAGAIN || sl_rt_last_error() == EWOULDBLOCK);
            assert(sl_rt_io_wait(server, 0, 0, 0, deadline) == 0);
            continue;
        }
        if (!count) break;
        assert(count <= (int64_t)sizeof(words));
        for (int64_t i = 0; i < count; ++i) assert(((unsigned char *)words)[i] == 0xa5);
        received += count;
    }
    assert(received == sent);
    struct linger reset = {1, 0};
    assert(setsockopt(server, SOL_SOCKET, SO_LINGER, &reset, sizeof(reset)) == 0);
    assert(close(server) == 0);
    assert(sl_rt_io_wait(client, 0, 0, 0, deadline) == 0);
    assert(sl_rt_io_read(client, words, 8192, 0, 1) == -1);
    assert(sl_rt_last_error() == ECONNRESET);
    assert(sl_rt_io_write(client, payload, sizeof(payload), 0, 1) == -1);
    assert(sl_rt_last_error() == EPIPE);
    assert(close(client) == 0 && close(listener) == 0);
    assert(descriptors() == baseline);
}

static void refused_connection(void) {
    int baseline = descriptors();
    /* A bound non-listener reserves the port without accepting connections. */
    int reserved = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, IPPROTO_TCP);
    assert(reserved >= 0);
    struct sockaddr_in address;
    memset(&address, 0, sizeof(address));
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    assert(bind(reserved, (struct sockaddr *)&address, sizeof(address)) == 0);
    socklen_t size = sizeof(address);
    assert(getsockname(reserved, (struct sockaddr *)&address, &size) == 0);
    uint64_t endpoint[5] = {4, 0, UINT64_C(0x7f000001), 0, ntohs(address.sin_port)};
    int before = closed_count;
    assert(sl_rt_net_connect(endpoint, 5, 0, 0, now() + INT64_C(2000000000)) == -1);
    assert(sl_rt_last_error() == ECONNREFUSED && closed_count == before + 1);
    assert(fcntl(reserved, F_GETFD) >= 0 && close(reserved) == 0);
    assert(descriptors() == baseline);
}

static void reuse_settings(uint64_t family) {
    int baseline = descriptors();
    for (int address_reuse = 0; address_reuse <= 1; ++address_reuse) {
        for (int port_reuse = 0; port_reuse <= 1; ++port_reuse) {
            uint64_t endpoint[5] = {family, 0, family == 4 ? UINT64_C(0x7f000001) : 1, 0, 0};
            uint64_t local[5];
            int first = (int)sl_rt_net_listen(endpoint, 5, 8, address_reuse, port_reuse);
            assert(first >= 0 && sl_rt_net_address(first, local, 5, 0) == 0);
            int value = -1;
            socklen_t size = sizeof(value);
            assert(getsockopt(first, SOL_SOCKET, SO_REUSEADDR, &value, &size) == 0);
            assert(size == sizeof(value) && value == address_reuse);
            size = sizeof(value); value = -1;
            assert(getsockopt(first, SOL_SOCKET, SO_REUSEPORT, &value, &size) == 0);
            assert(size == sizeof(value) && value == port_reuse);
            if (family == 6) {
                size = sizeof(value); value = -1;
                assert(getsockopt(first, IPPROTO_IPV6, IPV6_V6ONLY, &value, &size) == 0);
                assert(size == sizeof(value) && value == 1);
            }
            int second = (int)sl_rt_net_listen(local, 5, 8, address_reuse, port_reuse);
            if (port_reuse) {
                assert(second >= 0);
                assert(close(second) == 0);
                /* Reuse must be enabled on both listeners, not inherited. */
                assert(sl_rt_net_listen(local, 5, 8, address_reuse, 0) == -1);
                assert(sl_rt_last_error() == EADDRINUSE);
            } else {
                assert(second == -1 && sl_rt_last_error() == EADDRINUSE);
            }
            assert(close(first) == 0);
        }
    }
    assert(descriptors() == baseline);
}

int main(void) {
    roundtrip(4);
    roundtrip(6);
    validation();
    reuse_and_zero();
    backpressure_and_reset();
    refused_connection();
    reuse_settings(4);
    reuse_settings(6);
    puts("native TCP ok");
    return 0;
}
