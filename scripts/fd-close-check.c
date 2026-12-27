/* The injected close releases a real descriptor before reporting an error.
 * Reusing its number makes a retry observable without signal timing races. */
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>

typedef struct SlString SlString;
int64_t sl_rt_fd_close(int64_t descriptor);
void sl_rt_fd_drop(int64_t descriptor);
int64_t sl_rt_last_error(void);
int64_t sl_rt_process_close(int64_t descriptor);
SlString *sl_rt_read_line(void);
void sl_rt_string_drop(SlString *string);

static int close_calls;
static int real_close_calls;
static int close_error;
static int reuse_from = -1;
static int closed_descriptor = -1;

int sl_test_close(int descriptor) {
    close_calls++;
    closed_descriptor = descriptor;
    /* EBADF exercises error capture without an intentional bad close that
     * descriptor-tracking tools correctly diagnose as a test bug. */
    if (close_error == EBADF) {
        errno = EBADF;
        return -1;
    }
    real_close_calls++;
    int result = close(descriptor);
    if (result == 0 && close_error != 0) {
        if (reuse_from >= 0) {
            assert(dup2(reuse_from, descriptor) == descriptor);
        }
        errno = close_error;
        return -1;
    }
    return result;
}

static void reset_close(void) {
    close_calls = 0;
    real_close_calls = 0;
    close_error = 0;
    reuse_from = -1;
    closed_descriptor = -1;
}

static void seed_status(int64_t status) {
    if (status == 0) {
        assert(sl_rt_process_close(-1) == 0);
    } else if (status == EBADF) {
        assert(sl_rt_fd_close(-1) == -1);
    } else {
        assert(status == -1);
        SlString *empty = sl_rt_read_line();
        sl_rt_string_drop(empty);
    }
    assert(sl_rt_last_error() == status);
    reset_close();
}

static void assert_closed(int descriptor) {
    errno = 0;
    assert(fcntl(descriptor, F_GETFD) == -1);
    assert(errno == EBADF);
}

static void explicit_success_and_bad_fd(void) {
    int channel[2];
    assert(pipe(channel) == 0);
    seed_status(EBADF);
    assert(sl_rt_fd_close(channel[0]) == 0);
    assert(sl_rt_last_error() == 0);
    assert(close_calls == 1 && closed_descriptor == channel[0]);
    assert_closed(channel[0]);
    reset_close();
    close_error = EBADF;
    errno = E2BIG;
    assert(sl_rt_fd_close(channel[0]) == -1);
    assert(sl_rt_last_error() == EBADF);
    assert(close_calls == 1 && closed_descriptor == channel[0]);
    assert(real_close_calls == 0);
    assert_closed(channel[0]);
    assert(close(channel[1]) == 0);
}

static void reject_invalid_widths(void) {
    int channel[2];
    assert(pipe(channel) == 0);
    const int64_t invalid[] = {
        -1, INT64_MIN, INT64_MAX, (int64_t)INT_MAX + 1,
        (INT64_C(1) << 32) + channel[0]
    };
    for (unsigned index = 0; index < sizeof invalid / sizeof *invalid; index++) {
        seed_status(0);
        assert(sl_rt_fd_close(invalid[index]) == -1);
        assert(sl_rt_last_error() == EBADF);
        assert(close_calls == 0);
        errno = E2BIG;
        sl_rt_fd_drop(invalid[index]);
        assert(errno == E2BIG);
        assert(sl_rt_last_error() == EBADF);
        assert(close_calls == 0);
        assert(fcntl(channel[0], F_GETFD) >= 0);
    }
    assert(close(channel[0]) == 0);
    assert(close(channel[1]) == 0);
}

static void cleanup_preserves_status(void) {
    const int64_t statuses[] = {0, EBADF, -1};
    const int errors[] = {0, EINTR, EIO};
    const int previous_errno[] = {0, E2BIG};
    for (unsigned state = 0; state < sizeof statuses / sizeof *statuses; state++) {
        for (unsigned fault = 0; fault < sizeof errors / sizeof *errors; fault++) {
            for (unsigned old = 0; old < sizeof previous_errno / sizeof *previous_errno; old++) {
                int channel[2];
                assert(pipe(channel) == 0);
                seed_status(statuses[state]);
                close_error = errors[fault];
                errno = previous_errno[old];
                sl_rt_fd_drop(channel[0]);
                assert(errno == previous_errno[old]);
                assert(sl_rt_last_error() == statuses[state]);
                assert(close_calls == 1 && closed_descriptor == channel[0]);
                assert_closed(channel[0]);
                assert(close(channel[1]) == 0);
                reset_close();
            }
        }
    }
}

static void no_retry_after_reuse(void) {
    const int errors[] = {EINTR, EIO};
    for (unsigned fault = 0; fault < sizeof errors / sizeof *errors; fault++) {
        for (int fallback = 0; fallback < 2; fallback++) {
            int channel[2];
            assert(pipe(channel) == 0);
            seed_status(-1);
            close_error = errors[fault];
            reuse_from = channel[1];
            errno = E2BIG;
            if (fallback) {
                sl_rt_fd_drop(channel[0]);
                assert(errno == E2BIG);
                assert(sl_rt_last_error() == -1);
            } else {
                assert(sl_rt_fd_close(channel[0]) == -1);
                assert(sl_rt_last_error() == errors[fault]);
            }
            assert(close_calls == 1);
            assert(fcntl(channel[0], F_GETFD) >= 0);
            reset_close();
            assert(close(channel[0]) == 0);
            assert(close(channel[1]) == 0);
        }
    }
}

int main(void) {
    explicit_success_and_bad_fd();
    reject_invalid_widths();
    cleanup_preserves_status();
    no_retry_after_reuse();
    puts("fd-close-check: close once, retained error state and reused descriptors ... ok");
    return 0;
}
