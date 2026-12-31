#import <Foundation/Foundation.h>

// Exercise the packaged matcher without requesting microphone access.
@protocol ConsentMatcher
+ (BOOL)heard:(NSString *)text;
@end

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 2) return 1;
        NSBundle *plugin = [NSBundle bundleWithPath:[NSString stringWithUTF8String:argv[1]]];
        NSError *error = nil;
        if (![plugin loadAndReturnError:&error]) {
            NSLog(@"Cannot load the packaged voice plug-in: %@", error);
            return 1;
        }
        Class<ConsentMatcher> matcher = [plugin classNamed:@"GoddardVoiceConsent"];
        for (NSString *phrase in @[@"Go ahead", @"Sure, GO-AHEAD!", @"go… ahead please"]) {
            if (![matcher heard:phrase]) return 2;
        }
        for (NSString *phrase in @[@"", @"go", @"go away", @"ago ahead", @"go aheads"]) {
            if ([matcher heard:phrase]) return 3;
        }
        return 0;
    }
}
