/* Replay fixture, preloaded into the original and the port alike: the wall clock stands still at
 * 2026-01-03T00:00:00Z, so `get_current_time`, `get_time_ago` and the date `convert_time` assumes
 * answer the same in every run. Monotonic clocks (timeouts, the event loop) are untouched. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <sys/time.h>
#include <time.h>

#define FROZEN 1767398400

int clock_gettime(clockid_t id, struct timespec *ts) {
    static int (*real)(clockid_t, struct timespec *);
    if (id == CLOCK_REALTIME || id == CLOCK_REALTIME_COARSE) {
        ts->tv_sec = FROZEN;
        ts->tv_nsec = 0;
        return 0;
    }
    if (!real) real = dlsym(RTLD_NEXT, "clock_gettime");
    return real(id, ts);
}

time_t time(time_t *out) {
    if (out) *out = FROZEN;
    return FROZEN;
}

int gettimeofday(struct timeval *tv, void *tz) {
    (void)tz;
    if (tv) {
        tv->tv_sec = FROZEN;
        tv->tv_usec = 0;
    }
    return 0;
}
