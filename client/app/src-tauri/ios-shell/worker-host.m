#import <Foundation/Foundation.h>
#include <unistd.h>

@protocol SituateShellWorkerHost
+ (int)available;
+ (void *)create;
+ (void)destroy:(void *)job;
+ (void)cancel:(void *)job;
+ (int)run:(void *)job cwd:(const char *)cwd script:(const char *)script output:(int)output errors:(int)errors;
@end

// Cargo also links a standalone library; the Swift host is linked by Xcode into the application.
static Class<SituateShellWorkerHost> host(void) {
    return (Class<SituateShellWorkerHost>)NSClassFromString(@"SituateShellWorkerHost");
}

int situate_ios_shell_available(void) {
    Class<SituateShellWorkerHost> workerHost = host();
    return [(id)workerHost respondsToSelector:@selector(run:cwd:script:output:errors:)] && [workerHost available];
}

void *situate_ios_shell_create(void) {
    return [host() create];
}

void situate_ios_shell_destroy(void *job) {
    [host() destroy:job];
}

void situate_ios_shell_cancel(void *job) {
    [host() cancel:job];
}

int situate_ios_shell_run(void *job, const char *cwd, const char *script, int output, int errors) {
    @autoreleasepool {
        Class<SituateShellWorkerHost> workerHost = host();
        if (workerHost) return [workerHost run:job cwd:cwd script:script output:output errors:errors];
        close(output);
        close(errors);
        return -1;
    }
}
