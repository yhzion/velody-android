/* The made-up clock: what a process under LD_PRELOAD=this reads as the time, moved by two numbers in the file VELODY_WORLD_CLOCK
   (int64 nanoseconds: wall clock, steady clock), read at every call, so that the runner can move it at any moment.

   Waits with an absolute end are moved back, or a moved clock would make them end at once or never: clock_nanosleep (Python's
   time.sleep), sem_clockwait (Python's locks), pthread_cond_* (the GIL), and the futex system call, which Rust's std and tokio
   make themselves with an end taken from the clock they read here.

   After a jump the runner sends SIGRTMIN+5: a sleeper wakes with EINTR, asks the clock again and sleeps what is left. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static const volatile int64_t *moved;
static int (*real_gettime)(clockid_t, struct timespec *);
static long (*real_syscall)(long, ...);

static void nothing(int signal) { (void)signal; }

__attribute__((constructor)) static void start(void) {
    real_gettime = dlsym(RTLD_NEXT, "clock_gettime");
    real_syscall = dlsym(RTLD_NEXT, "syscall");
    const char *path = getenv("VELODY_WORLD_CLOCK");
    int fd = path ? open(path, O_RDONLY | O_CLOEXEC) : -1;
    if (fd >= 0) {
        void *map = mmap(NULL, 16, PROT_READ, MAP_SHARED, fd, 0);
        if (map != MAP_FAILED) moved = map;
        close(fd);
    }
    struct sigaction act = {0};
    act.sa_handler = nothing; /* without SA_RESTART: the wait in the kernel ends */
    sigaction(SIGRTMIN + 5, &act, NULL);
}

static int64_t offset(clockid_t clock) {
    if (!moved) return 0;
    switch (clock) {
    case CLOCK_REALTIME:
    case CLOCK_REALTIME_COARSE:
    case CLOCK_TAI:
        return moved[0];
    case CLOCK_MONOTONIC:
    case CLOCK_MONOTONIC_COARSE:
    case CLOCK_MONOTONIC_RAW:
    case CLOCK_BOOTTIME:
        return moved[1];
    default:
        return 0; /* the processor time of a process is not the time of day */
    }
}

static void shift(struct timespec *at, int64_t by) {
    int64_t ns = (int64_t)at->tv_sec * 1000000000 + at->tv_nsec + by;
    if (ns < 0) ns = 0;
    at->tv_sec = ns / 1000000000;
    at->tv_nsec = ns % 1000000000;
}

int clock_gettime(clockid_t clock, struct timespec *at) {
    if (!real_gettime) start();
    int done = real_gettime(clock, at);
    if (done == 0) shift(at, offset(clock));
    return done;
}

int gettimeofday(struct timeval *restrict at, void *restrict zone) {
    (void)zone;
    struct timespec now;
    if (clock_gettime(CLOCK_REALTIME, &now)) return -1;
    if (at) {
        at->tv_sec = now.tv_sec;
        at->tv_usec = now.tv_nsec / 1000;
    }
    return 0;
}

time_t time(time_t *out) {
    struct timespec now;
    if (clock_gettime(CLOCK_REALTIME, &now)) return -1;
    if (out) *out = now.tv_sec;
    return now.tv_sec;
}

/* An absolute end as the caller's clock says it, as the kernel's clock would. */
static struct timespec back(const struct timespec *end, clockid_t clock) {
    struct timespec real = *end;
    shift(&real, -offset(clock));
    return real;
}

int clock_nanosleep(clockid_t clock, int flags, const struct timespec *request, struct timespec *remain) {
    static int (*next)(clockid_t, int, const struct timespec *, struct timespec *);
    if (!next) next = dlsym(RTLD_NEXT, "clock_nanosleep");
    struct timespec real;
    if (flags & TIMER_ABSTIME) {
        real = back(request, clock);
        request = &real;
    }
    return next(clock, flags, request, remain);
}

int sem_clockwait(sem_t *sem, clockid_t clock, const struct timespec *end) {
    static int (*next)(sem_t *, clockid_t, const struct timespec *);
    if (!next) next = dlsym(RTLD_NEXT, "sem_clockwait");
    struct timespec real = back(end, clock);
    return next(sem, clock, &real);
}

int sem_timedwait(sem_t *sem, const struct timespec *end) {
    static int (*next)(sem_t *, const struct timespec *);
    if (!next) next = dlsym(RTLD_NEXT, "sem_timedwait");
    struct timespec real = back(end, CLOCK_REALTIME);
    return next(sem, &real);
}

int pthread_cond_clockwait(pthread_cond_t *cond, pthread_mutex_t *mutex, clockid_t clock, const struct timespec *end) {
    static int (*next)(pthread_cond_t *, pthread_mutex_t *, clockid_t, const struct timespec *);
    if (!next) next = dlsym(RTLD_NEXT, "pthread_cond_clockwait");
    struct timespec real = back(end, clock);
    return next(cond, mutex, clock, &real);
}

int pthread_cond_timedwait(pthread_cond_t *cond, pthread_mutex_t *mutex, const struct timespec *end) {
    static int (*next)(pthread_cond_t *, pthread_mutex_t *, const struct timespec *);
    if (!next) next = dlvsym(RTLD_NEXT, "pthread_cond_timedwait", "GLIBC_2.3.2");
    /* Which clock the condition counts in is not to be asked; a date is past 1e9 s, a time since boot is not. */
    struct timespec real = back(end, end->tv_sec > 1000000000 ? CLOCK_REALTIME : CLOCK_MONOTONIC);
    return next(cond, mutex, &real);
}

long syscall(long number, ...) {
    va_list list;
    va_start(list, number);
    long a[6];
    for (int i = 0; i < 6; i++) a[i] = va_arg(list, long);
    va_end(list);
    if (!real_syscall) start();
    struct timespec real;
    if (number == SYS_futex && a[3]) {
        int command = a[1] & FUTEX_CMD_MASK;
        if (command == FUTEX_WAIT_BITSET) { /* the one futex wait whose end is absolute */
            real = back((const struct timespec *)a[3], a[1] & FUTEX_CLOCK_REALTIME ? CLOCK_REALTIME : CLOCK_MONOTONIC);
            a[3] = (long)&real;
        }
    }
    return real_syscall(number, a[0], a[1], a[2], a[3], a[4], a[5]);
}
