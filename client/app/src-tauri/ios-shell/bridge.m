#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

static struct {
    void (*initialize)(void);
    NSError *(*add_commands)(NSString *);
    void (*switch_session)(const void *);
    void (*close_session)(const void *);
    void (*set_context)(const void *);
    void (*set_directory)(NSURL *);
    void (*set_streams)(FILE *, FILE *, FILE *);
    pid_t (*reserve)(void);
    int (*execute)(const char *);
    void (*wait)(pid_t);
    int (*status)(void);
    void (*release)(pid_t);
    int (*register_streams)(FILE *, FILE *, FILE *, void **);
    int (*cancel_streams)(void *);
    void (*wait_streams)(void *);
    void (*unregister_streams)(void **);
    int *dash_slots;
    bool *join;
} api;

int situate_ios_shell_available(void) {
    static dispatch_once_t once;
    static bool available;
    dispatch_once(&once, ^{
        NSBundle *bundle = NSBundle.mainBundle;
        NSBundle *frameworkBundle = bundle;
        if ([bundle.bundleURL.pathExtension isEqualToString:@"appex"]) {
            // iOS embeds shared frameworks in the containing application, not the extension.
            NSURL *container = bundle.bundleURL.URLByDeletingLastPathComponent;
            if (![container.lastPathComponent isEqualToString:@"Extensions"]) return;
            frameworkBundle = [NSBundle bundleWithURL:container.URLByDeletingLastPathComponent];
        }
        NSString *frameworks = frameworkBundle.privateFrameworksPath;
        if (!frameworks || ![bundle pathForResource:@"commandDictionary" ofType:@"plist"] ||
            ![bundle pathForResource:@"extraCommandsDictionary" ofType:@"plist"] ||
            ![NSFileManager.defaultManager fileExistsAtPath:
                [frameworks stringByAppendingPathComponent:@"dash.framework/dash"]]) return;
        void *image = dlopen([frameworks stringByAppendingPathComponent:
            @"ios_system.framework/ios_system"].fileSystemRepresentation, RTLD_NOW | RTLD_LOCAL);
        if (!image) return;
#define LOAD(member, symbol) do { \
    api.member = dlsym(image, #symbol); \
    if (!api.member) { dlclose(image); return; } \
} while (0)
        LOAD(initialize, initializeEnvironment);
        LOAD(add_commands, addCommandList);
        LOAD(switch_session, ios_switchSession);
        LOAD(close_session, ios_closeSession);
        LOAD(set_context, ios_setContext);
        LOAD(set_directory, ios_setDirectoryURL);
        LOAD(set_streams, ios_setStreams);
        LOAD(reserve, ios_fork);
        LOAD(execute, ios_system);
        LOAD(wait, ios_waitpid);
        LOAD(status, ios_getCommandStatus);
        LOAD(release, ios_releaseThreadId);
        LOAD(register_streams, ashell_register_owned_streams);
        LOAD(cancel_streams, ashell_cancel_owned_streams);
        LOAD(wait_streams, ashell_wait_owned_streams);
        LOAD(unregister_streams, ashell_unregister_owned_streams);
        LOAD(dash_slots, numDashCommands);
        LOAD(join, joinMainThread);
#undef LOAD
        available = true;
    });
    return available;
}

typedef struct {
    pthread_mutex_t lock;
    void *owner;
    bool cancelled;
} ShellJob;

ShellJob *situate_ios_shell_create(void) {
    ShellJob *job = calloc(1, sizeof(*job));
    if (job && pthread_mutex_init(&job->lock, NULL) != 0) {
        free(job);
        return NULL;
    }
    return job;
}

void situate_ios_shell_cancel(ShellJob *job) {
    pthread_mutex_lock(&job->lock);
    job->cancelled = true;
    if (job->owner) api.cancel_streams(job->owner);
    pthread_mutex_unlock(&job->lock);
}

void situate_ios_shell_destroy(ShellJob *job) {
    pthread_mutex_destroy(&job->lock);
    free(job);
}

int situate_ios_shell_run(ShellJob *job, const char *path, const char *command, int out_fd, int err_fd) {
    @autoreleasepool {
        FILE *input = fopen("/dev/null", "r");
        FILE *output = fdopen(out_fd, "w");
        FILE *errors = fdopen(err_fd, "w");
        int result = -1;
        @try {
            if (!input || !output || !errors || !situate_ios_shell_available()) return -1;
            static dispatch_once_t once;
            static bool initialized;
            dispatch_once(&once, ^{
                api.initialize();
                *api.dash_slots = 1;
                *api.join = true;
                initialized = !api.add_commands([NSBundle.mainBundle pathForResource:
                    @"extraCommandsDictionary" ofType:@"plist"]);
            });
            NSString *directory = [NSString stringWithUTF8String:path];
            NSFileManager *files = NSFileManager.defaultManager;
            NSString *initial = files.currentDirectoryPath;
            if (!initialized || !directory || ![files changeCurrentDirectoryPath:directory]) return -1;
            __attribute__((objc_precise_lifetime)) NSString *identity = NSUUID.UUID.UUIDString;
            const char *session = identity.UTF8String;
            api.switch_session(session);
            api.set_context(session);
            api.set_directory([NSURL fileURLWithPath:directory isDirectory:YES]);
            api.set_streams(input, output, errors);
            void *owner = NULL;
            if (api.register_streams(input, output, errors, &owner) == 0) {
                pthread_mutex_lock(&job->lock);
                job->owner = owner;
                bool cancelled = job->cancelled;
                pthread_mutex_unlock(&job->lock);
                if (!cancelled) {
                    pid_t pid = api.reserve();
                    api.execute(command);
                    api.wait(pid);
                    result = api.status();
                    api.release(pid);
                } else {
                    result = 130;
                }
                api.wait_streams(owner);
                pthread_mutex_lock(&job->lock);
                job->owner = NULL;
                pthread_mutex_unlock(&job->lock);
                api.unregister_streams(&owner);
            }
            api.close_session(session);
            if (![files changeCurrentDirectoryPath:initial]) result = -2;
        } @finally {
            if (input) fclose(input);
            if (output) fclose(output); else close(out_fd);
            if (errors) fclose(errors); else close(err_fd);
        }
        return result;
    }
}
