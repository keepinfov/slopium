#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <time.h>

int64_t sl_rt_time_sleep(int64_t nanoseconds);
int64_t sl_rt_last_error(void);
int64_t sl_rt_time_monotonic(void);

#ifdef TIME_SLEEP_WRAP
static int calls;
static int answer;
static time_t seconds;
static long nanos;

int __wrap_clock_nanosleep(clockid_t clock, int flags,
                          const struct timespec *duration,
                          struct timespec *remaining) {
    calls++;
    assert(calls == 1);
    assert(clock == CLOCK_MONOTONIC && flags == 0 && remaining == NULL);
    assert(duration->tv_sec == seconds && duration->tv_nsec == nanos);
    errno = EDOM;
    return answer;
}

static void check(int64_t duration, time_t sec, long ns, int result) {
    calls = 0;
    seconds = sec;
    nanos = ns;
    answer = result;
    assert(sl_rt_time_sleep(duration) == (result == 0 ? 0 : -1));
    assert(sl_rt_last_error() == result);
    assert(calls == 1);
}
#endif

int main(void) {
    assert(sl_rt_time_sleep(-1) == -1 && sl_rt_last_error() == EINVAL);
    assert(sl_rt_time_sleep(INT64_MIN) == -1 && sl_rt_last_error() == EINVAL);
    errno = EDOM;
    assert(sl_rt_time_sleep(0) == 0 && sl_rt_last_error() == 0);
#ifdef TIME_SLEEP_WRAP
    assert(calls == 0);
    check(1, 0, 1, 0);
    check(1000000001, 1, 1, 0);
    check(INT64_MAX, 9223372036LL, 854775807, 0);
    check(1, 0, 1, EINTR);
    check(1, 0, 1, EOVERFLOW);
    check(1, 0, 1, 0);
#else
    int64_t start = sl_rt_time_monotonic();
    assert(sl_rt_last_error() == 0);
    assert(sl_rt_time_sleep(1000000) == 0 && sl_rt_last_error() == 0);
    int64_t end = sl_rt_time_monotonic();
    assert(sl_rt_last_error() == 0 && end - start >= 1000000);
#endif
    return 0;
}
