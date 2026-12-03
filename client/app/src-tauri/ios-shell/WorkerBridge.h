#include <sys/types.h>

void *situate_ios_shell_create(void);
void situate_ios_shell_destroy(void *job);
int situate_ios_shell_run(void *job, const char *path, const char *command, int output, int errors);
