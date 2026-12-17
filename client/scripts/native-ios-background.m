#import <UIKit/UIKit.h>

@interface SituateSmokeBackgroundObserver : NSObject
@end

@implementation SituateSmokeBackgroundObserver
+ (void)load {
    @autoreleasepool {
        NSDictionary *environment = NSProcessInfo.processInfo.environment;
        if (![environment[@"SITUATE_NATIVE_IOS_PHASE"] isEqualToString:@"exercise"]) return;
        NSString *launch = environment[@"SITUATE_NATIVE_IOS_LAUNCH_ID"];
        if (![[NSUUID alloc] initWithUUIDString:launch]) return;
        NSString *name = [@".native-ios-smoke-background-" stringByAppendingString:launch];
        NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:name];
        [NSNotificationCenter.defaultCenter
            addObserverForName:UIApplicationDidEnterBackgroundNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *notification) {
                        [NSUUID.UUID.UUIDString writeToFile:path
                                                atomically:YES
                                                  encoding:NSUTF8StringEncoding
                                                     error:NULL];
                    }];
    }
}
@end
