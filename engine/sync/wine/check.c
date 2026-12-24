/* Threads that take work from two piles through the patched msync.c, on whatever
 * system this runs on. Every job has to be done, and nothing may be left lying.
 * What the file needs from Wine and the Mac is faked first. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
typedef int NTSTATUS, LONG, BOOL;
typedef unsigned char BOOLEAN;
typedef unsigned int DWORD, ULONG;
typedef long long LONGLONG;
typedef unsigned long long ULONGLONG;
typedef union {
    long long QuadPart;
} LARGE_INTEGER;
#define TRUE 1
#define FALSE 0
#define C_ASSERT(e) _Static_assert(e, #e)
#define MAXIMUM_WAIT_OBJECTS 64
#define TIMEOUT_INFINITE (((LONGLONG)0x7fffffff) << 32 | 0xffffffff)
enum {
    STATUS_SUCCESS = 0,
    STATUS_ABANDONED = 0x80,
    STATUS_ABANDONED_WAIT_0 = 0x80,
    STATUS_USER_APC = 0xc0,
    STATUS_TIMEOUT = 0x102,
    STATUS_PENDING = 0x103,
    STATUS_SEMAPHORE_LIMIT_EXCEEDED = (int)0xc0000047,
    STATUS_MUTANT_NOT_OWNED = (int)0xc0000046
};
enum {
    MSYNC_SEMAPHORE = 1,
    MSYNC_AUTO_EVENT,
    MSYNC_MANUAL_EVENT,
    MSYNC_MUTEX,
    MSYNC_AUTO_SERVER,
    MSYNC_MANUAL_SERVER,
    MSYNC_QUEUE
};
#define SELECT_INTERRUPTIBLE 1
#define SELECT_ALERTABLE 2
#define ERR(...)                                                                                   \
    do {                                                                                           \
        fprintf(stderr, __VA_ARGS__);                                                              \
        abort();                                                                                   \
    } while (0)
#define MACH_MSG_SUCCESS 0
#define MACH_SEND_MSG 1
#define MACH_PORT_NULL 0
#define MACH_MSG_TIMEOUT_NONE 0
#define UL_COMPARE_AND_WAIT_SHARED 3
#define ULF_NO_ERRNO 0
typedef int mach_msg_return_t;
typedef unsigned mach_msg_bits_t;
typedef unsigned long mach_vm_size_t;
typedef struct {
    unsigned msgh_bits, msgh_id, msgh_size, msgh_remote_port;
} mach_msg_header_t;
static const unsigned msgh_bits_send = 0;
static unsigned server_port;
static int *shm_tid_map;
static __thread int me;
static DWORD GetCurrentThreadId(void) { return me; }
static int mach_msg2(void *a, ...) { abort(); }
static int server_register_wait(unsigned id, const int *o, void *const *s, int a, void *as, int n) {
    fprintf(stderr, "list full\n");
    abort();
}
static void server_remove_wait(unsigned id, const int *o, void *const *s, int a, void *as, int n) {
    abort();
}
static int ulock_wait(unsigned op, void *a, uint64_t v, uint64_t ns) { abort(); }
static NTSTATUS server_wait(void *a, int b, unsigned c, const LARGE_INTEGER *t) {
    return STATUS_USER_APC;
}
static void NtQuerySystemTime(LARGE_INTEGER *n) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    n->QuadPart = t.tv_sec * 10000000ll + t.tv_nsec / 100;
}
static LONGLONG update_timeout(ULONGLONG end) {
    LARGE_INTEGER n;
    NtQuerySystemTime(&n);
    LONGLONG l = end - n.QuadPart;
    return l < 0 ? 0 : l;
}
static struct {
    int low, high;
    unsigned short type, ref;
    int mw;
} objs[64] __attribute__((aligned(16)));
static void *get_shm(int i) { return &objs[i]; }
#include "msync.inc"

static int make(int type, int low, int high) {
    static int n;
    n++;
    objs[n].low = low;
    objs[n].high = high;
    objs[n].type = type;
    objs[n].ref = 1;
    return n;
}
static unsigned rnd(unsigned *s) {
    *s = *s * 1103515245 + 12345;
    return *s >> 16;
}
static int A, B, M, STOP, DONE, W;
static atomic_int got_a, got_b, all, apcs;
static NTSTATUS wait1(int o) { return msync_wait_objs(1, &o, 1, 0, NULL); }
/* Jobs of two kinds; some take both at once, some need a mutex with it, some
 * give up, some are interrupted. A job is one count of A and one of B. */
static void *worker(void *arg) {
    int id = (int)(intptr_t)arg;
    unsigned s = id * 7919;
    me = id * 4;
    int alert = 40 + id;
    objs[alert].type = MSYNC_MANUAL_EVENT;
    for (;;) {
        int both[3] = {A, B, M}, any[3] = {STOP, id & 1 ? A : B, id & 1 ? B : A};
        LARGE_INTEGER t = {.QuadPart = -(long long)(rnd(&s) % 3000)};
        int kind = id % 4;
        NTSTATUS r;
        if (kind == 0) { /* all of three, gives up so that it can see STOP */
            t.QuadPart -= 10000;
            r = msync_wait_objs(3, both, 0, id & 4 ? alert : 0, &t);
            if (r == 0) {
                assert(objs[M].low == me);
                msync_release_mutex_obj(M, NULL);
                all++;
                msync_release_semaphore_obj(DONE, 2, NULL);
            } else
                assert(r == STATUS_TIMEOUT || r == STATUS_USER_APC);
            if (objs[STOP].low)
                return 0;
        } else {
            r = msync_wait_objs(3, any, 1, kind == 3 ? alert : 0, kind == 1 ? NULL : &t);
            if (r == 0)
                return 0;
            if (r == 1 || r == 2) {
                (any[r] == A ? &got_a : &got_b)[0]++;
                msync_release_semaphore_obj(DONE, 1, NULL);
            } else if (r == STATUS_USER_APC) {
                apcs++;
                msync_reset_event_obj(alert, NULL);
            } else
                assert(r == STATUS_TIMEOUT);
        }
        if (kind == 0)
            msync_reset_event_obj(alert, NULL);
    }
}
static void *killjoy(void *arg) {
    unsigned s = 5;
    me = 900;
    while (!objs[STOP].low) {
        usleep(rnd(&s) % 200);
        msync_set_event_obj(41 + rnd(&s) % 9, NULL);
    }
    return 0;
}
int main(int c, char **v) {
    unsigned s = atoi(v[1]);
    int rounds = atoi(v[2]);
    me = 800;
    shm_tid_map = mmap(0, 128 << 20, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    A = make(MSYNC_SEMAPHORE, 0, 1000);
    B = make(MSYNC_SEMAPHORE, 0, 1000);
    M = make(MSYNC_MUTEX, 0, 0);
    STOP = make(MSYNC_MANUAL_EVENT, 0, 0);
    DONE = make(MSYNC_SEMAPHORE, 0, 100000);
    /* 1, 5 and 9 are of kind 1, which never gives up. */
    pthread_t t[10];
    for (int i = 1; i <= 9; i++)
        pthread_create(&t[i], 0, worker, (void *)(intptr_t)i);
    pthread_create(&t[0], 0, killjoy, 0);
    long jobs = 0;
    for (int r = 0; r < rounds; r++) {
        int n = rnd(&s) % 6, m = rnd(&s) % 3;
        if (n)
            msync_release_semaphore_obj(A, n, NULL);
        if (m)
            msync_release_semaphore_obj(B, m, NULL);
        jobs += n + m;
        for (int i = 0; i < n + m; i++)
            assert(wait1(DONE) == 0);
    }
    msync_set_event_obj(STOP, NULL);
    for (int i = 0; i < 10; i++)
        pthread_join(t[i], 0);
    printf("%ld jobs: %d a, %d b, %d both, %d interrupted\n", jobs, got_a, got_b, all, apcs);
    assert(jobs == got_a + got_b + 2 * all && !objs[A].low && !objs[B].low && !objs[M].low);
    return 0;
}
