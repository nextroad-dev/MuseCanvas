/* Linux integration-test fixture only. The parent loads this into its test
 * subprocess, pauses after a real rename, then sends SIGKILL externally. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static int stopped;

static void stop_after_matching_rename(const char *source, const char *destination) {
    const char *expected = getenv("MC_TEST_KILL_RENAME_DESTINATION");
    const char *marker = getenv("MC_TEST_KILL_MARKER");
    if (!expected || !marker || strcmp(expected, destination) != 0 ||
        !__sync_bool_compare_and_swap(&stopped, 0, 1)) return;
    int fd = open(marker, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (fd < 0) _exit(120);
    const char *label = "real rename completed before external SIGKILL\n";
    if (write(fd, label, strlen(label)) < 0 || write(fd, source, strlen(source)) < 0 ||
        write(fd, "\n", 1) < 0 || write(fd, destination, strlen(destination)) < 0 ||
        write(fd, "\n", 1) < 0 || fsync(fd) != 0) _exit(121);
    close(fd);
    if (kill(getpid(), SIGSTOP) != 0) _exit(122);
}

int rename(const char *source, const char *destination) {
    int result = (int)syscall(SYS_renameat, AT_FDCWD, source, AT_FDCWD, destination);
    if (result == 0) stop_after_matching_rename(source, destination);
    return result;
}

int renameat(int source_fd, const char *source, int destination_fd, const char *destination) {
    int result = (int)syscall(SYS_renameat, source_fd, source, destination_fd, destination);
    if (result == 0) stop_after_matching_rename(source, destination);
    return result;
}

int renameat2(int source_fd, const char *source, int destination_fd, const char *destination, unsigned int flags) {
    int result = (int)syscall(SYS_renameat2, source_fd, source, destination_fd, destination, flags);
    if (result == 0) stop_after_matching_rename(source, destination);
    return result;
}
