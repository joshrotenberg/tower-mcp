/* Replay fixture, preloaded into the original and the port alike, so that nothing either of them
 * prints depends on the day or the second the run happens.
 *
 * - The wall clock starts within the second 2026-01-03T00:00:00Z, at a fraction that differs from
 *   run to run, and moves one microsecond each time it is read. It has to move: basic-memory
 *   clears a note's "not embedded yet" mark only when the mark is older than the pass that
 *   finished the note, and with a clock that stands still the mark stays and every later search
 *   reports a lag. The fraction differs so that the recorder, which runs the original several
 *   times, sees the microseconds of a time stamp change and does not compare them: how many
 *   times a server reads the clock is not something a port has to reproduce. The next second is
 *   at least a hundred thousand reads away.
 * - Files changed during the run report 2026-01-03T00:00:00Z as their times (basic-memory shows a
 *   note's modification date). Older files keep their own.
 * Monotonic clocks (timeouts, the event loop) are untouched. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdatomic.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>

#define START 1767398400

static atomic_long reads;
static time_t loaded;

static int (*real_clock_gettime)(clockid_t, struct timespec *);

__attribute__((constructor)) static void init(void) {
    struct timespec now;
    real_clock_gettime = dlsym(RTLD_NEXT, "clock_gettime");
    real_clock_gettime(CLOCK_REALTIME, &now);
    loaded = now.tv_sec;
    atomic_store(&reads, (now.tv_nsec / 1000) % 900000);
}

static long tick(void) { return atomic_fetch_add(&reads, 1) + 1; }

int clock_gettime(clockid_t id, struct timespec *ts) {
    if (id == CLOCK_REALTIME || id == CLOCK_REALTIME_COARSE) {
        long n = tick();
        ts->tv_sec = START + n / 1000000;
        ts->tv_nsec = (n % 1000000) * 1000;
        return 0;
    }
    if (!real_clock_gettime) real_clock_gettime = dlsym(RTLD_NEXT, "clock_gettime");
    return real_clock_gettime(id, ts);
}

time_t time(time_t *out) {
    time_t now = START + tick() / 1000000;
    if (out) *out = now;
    return now;
}

int gettimeofday(struct timeval *tv, void *tz) {
    long n = tick();
    (void)tz;
    tv->tv_sec = START + n / 1000000;
    tv->tv_usec = n % 1000000;
    return 0;
}

/* Files touched since shortly before the server started (the harness copies the fixture and
 * makes the home directory just before) count as changed during the run. */
static void settle(struct timespec *t) {
    if (loaded && t->tv_sec >= loaded - 600) {
        t->tv_sec = START;
        t->tv_nsec = 0;
    }
}

static int settled(int rc, struct stat *st) {
    if (rc == 0 && st) {
        settle(&st->st_atim);
        settle(&st->st_mtim);
        settle(&st->st_ctim);
    }
    return rc;
}

/* The stat entry points CPython uses, by the names this glibc and older ones export. */
#define WRAP_X(name, decl, call)                                  \
    int name decl {                                               \
        static int (*real) decl;                                  \
        if (!real) real = dlsym(RTLD_NEXT, #name);                \
        return settled(real call, (struct stat *)st);             \
    }

WRAP_X(__xstat, (int v, const char *p, struct stat *st), (v, p, st))
WRAP_X(__lxstat, (int v, const char *p, struct stat *st), (v, p, st))
WRAP_X(__fxstat, (int v, int fd, struct stat *st), (v, fd, st))
WRAP_X(__fxstatat, (int v, int d, const char *p, struct stat *st, int f), (v, d, p, st, f))
WRAP_X(__xstat64, (int v, const char *p, struct stat64 *st), (v, p, st))
WRAP_X(__lxstat64, (int v, const char *p, struct stat64 *st), (v, p, st))
WRAP_X(__fxstat64, (int v, int fd, struct stat64 *st), (v, fd, st))
WRAP_X(__fxstatat64, (int v, int d, const char *p, struct stat64 *st, int f), (v, d, p, st, f))
WRAP_X(stat, (const char *p, struct stat *st), (p, st))
WRAP_X(lstat, (const char *p, struct stat *st), (p, st))
WRAP_X(fstat, (int fd, struct stat *st), (fd, st))
WRAP_X(fstatat, (int d, const char *p, struct stat *st, int f), (d, p, st, f))
WRAP_X(stat64, (const char *p, struct stat64 *st), (p, st))
WRAP_X(lstat64, (const char *p, struct stat64 *st), (p, st))
WRAP_X(fstat64, (int fd, struct stat64 *st), (fd, st))
WRAP_X(fstatat64, (int d, const char *p, struct stat64 *st, int f), (d, p, st, f))
