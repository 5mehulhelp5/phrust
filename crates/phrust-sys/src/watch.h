/* A monitor may set Zend's atomic interrupt flag. Only the owning thread
 * enters Zend, under the shim's bailout guards. Registration pins the flag
 * until detach. Nothing takes the registry mutex on normal request pickup. */
#ifdef ZTS
#include <pthread.h>
#include <stdatomic.h>
#include <time.h>

struct phrust_watch {
    struct phrust_watch *next;
    zend_atomic_bool *interrupt;
    _Atomic uint64_t deadline; /* monotonic ns, 0 idle, 1 expired */
};
static _Thread_local struct phrust_watch watch;
static pthread_mutex_t watches_lock = PTHREAD_MUTEX_INITIALIZER;
static struct phrust_watch *watches;
static void (*previous_interrupt)(zend_execute_data *);

static uint64_t phrust_now_ns(void)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t) now.tv_sec * 1000000000 + now.tv_nsec;
}

static int phrust_expired(void)
{
    return atomic_load(&watch.deadline) == 1;
}

static void phrust_interrupt(zend_execute_data *frame)
{
    if (phrust_expired()) zend_bailout();
    if (previous_interrupt) previous_interrupt(frame);
}

static void phrust_watch_attach(void)
{
    watch.interrupt = &EG(vm_interrupt);
    atomic_store(&watch.deadline, 0);
    pthread_mutex_lock(&watches_lock);
    watch.next = watches;
    watches = &watch;
    pthread_mutex_unlock(&watches_lock);
}

static void phrust_watch_detach(void)
{
    pthread_mutex_lock(&watches_lock);
    struct phrust_watch **link = &watches;
    while (*link != &watch) link = &(*link)->next;
    *link = watch.next;
    pthread_mutex_unlock(&watches_lock);
    atomic_store(&watch.deadline, 0);
}

void phrust_arm_deadline(uint32_t seconds)
{
    atomic_store(&watch.deadline, phrust_now_ns() + (uint64_t) seconds * 1000000000);
}

size_t phrust_poll_deadlines(void)
{
    size_t overdue = 0;
    pthread_mutex_lock(&watches_lock);
    uint64_t now = phrust_now_ns();
    for (struct phrust_watch *w = watches; w; w = w->next) {
        uint64_t end = atomic_load(&w->deadline);
        /* Never interrupt a later request if this one has just finished. */
        if (end > 1 && end <= now &&
            atomic_compare_exchange_strong(&w->deadline, &end, 1)) {
            zend_atomic_bool_store_ex(w->interrupt, true);
            overdue++;
        } else if (end == 1) {
            overdue++;
        }
    }
    pthread_mutex_unlock(&watches_lock);
    return overdue;
}

static int phrust_disarm_deadline(void)
{
    return atomic_exchange(&watch.deadline, 0) == 1;
}
#else
void phrust_arm_deadline(uint32_t seconds) {}
size_t phrust_poll_deadlines(void) { return 0; }
static int phrust_expired(void) { return 0; }
static int phrust_disarm_deadline(void) { return 0; }
#endif
