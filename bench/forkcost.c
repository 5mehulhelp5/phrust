/* How long does fork() take, as a function of how much memory the parent holds?
 * This is the number that decides phrust's throughput ceiling when a child can
 * serve only one request: the zygote forks serially, so max requests/second is
 * at most 1 / fork_time. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <sys/mman.h>

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000.0 + ts.tv_nsec / 1e6;
}

int main(int argc, char **argv) {
    size_t mb = (argc > 1) ? (size_t) atoi(argv[1]) : 0;
    int reps = (argc > 2) ? atoi(argv[2]) : 200;

    int huge = (argc > 3) ? atoi(argv[3]) : 0;
    if (mb) {
        size_t bytes = mb * 1024 * 1024;
        char *buf;
        if (huge) {
            /* Transparent huge pages: 2 MB per page-table entry instead of
             * 4 KB, so fork copies ~512x fewer entries. Spec section 6.3. */
            buf = mmap(NULL, bytes, PROT_READ | PROT_WRITE,
                       MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
            madvise(buf, bytes, MADV_HUGEPAGE);
        } else {
            buf = malloc(bytes);
        }
        for (size_t i = 0; i < bytes; i += 4096) buf[i] = (char) i;
    }

    double start = now_ms();
    for (int i = 0; i < reps; i++) {
        pid_t pid = fork();
        if (pid == 0) _exit(0);
        waitpid(pid, NULL, 0);
    }
    double total = now_ms() - start;
    printf("  %-11s %4zu MB   fork+wait %6.3f ms   ceiling %6.0f forks/s\n",
           huge ? "huge pages" : "normal", mb, total / reps, 1000.0 * reps / total);
    return 0;
}
