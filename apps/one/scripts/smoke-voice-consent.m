#import <Foundation/Foundation.h>

// Exercise the packaged matcher without requesting microphone access.
@protocol ConsentMatcher
+ (unsigned)windows:(unsigned)remaining samples:(const float *)samples count:(unsigned)frames;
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
        float samples[4800] = {0};
        samples[1] = 1.0f;
        if ([matcher windows:0 samples:samples count:4800]) return 4;
        for (unsigned i = 0; i < 4800; i += 4) samples[i] = 0.011f;
        if ([matcher windows:0 samples:samples count:4800]) return 5;
        for (unsigned i = 0; i < 4800; i += 4) samples[i] = 0.013f;
        unsigned remaining = [matcher windows:0 samples:samples count:4800];
        if (remaining != 8 || [matcher windows:1 samples:samples count:4800] != 8) return 6;
        memset(samples, 0, sizeof(samples));
        for (unsigned i = 1; i <= 8; i++) {
            remaining = [matcher windows:remaining samples:samples count:4800];
            if (remaining != 8 - i) return 7;
        }
        return 0;
    }
}
