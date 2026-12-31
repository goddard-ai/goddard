#import <AppKit/AppKit.h>

// Exercise the relocated plug-in without starting NSApplication or sending
// synthetic input to the desktop.
@protocol HistoryRouter
+ (NSEvent *)routeMouse:(NSEvent *)event inWindow:(NSWindow *)window;
@end

@interface Input : NSObject
@property BOOL isKeyWindow;
@property (weak) NSWindow *window;
@property NSEventType type;
@property NSInteger buttonNumber;
@property NSEventPhase phase;
@property CGFloat deltaX;
@end
@implementation Input
@end

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 2) return 1;
        NSBundle *app = [NSBundle bundleWithPath:[NSString stringWithUTF8String:argv[1]]];
        NSBundle *plugin = [NSBundle bundleWithPath:[app.builtInPlugInsPath stringByAppendingPathComponent:@"Trackpad.bundle"]];
        NSError *error = nil;
        if (![plugin loadAndReturnError:&error]) {
            NSLog(@"Cannot load the packaged navigation plug-in: %@", error);
            return 1;
        }
        Class<HistoryRouter> router = [plugin classNamed:@"GoddardTrackpad"];
        Input *input = [Input new];
        NSWindow *window = (id)input;
        input.window = window;
        input.isKeyWindow = YES;
        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        NSMutableArray *moves = [NSMutableArray new];
        for (NSString *name in @[@"GoddardNavigateBack", @"GoddardNavigateForward"]) {
            [center addObserverForName:name object:nil queue:nil usingBlock:^(NSNotification *note) {
                [moves addObject:note.name];
            }];
        }
        void (^check)(NSString *) = ^(NSString *expected) {
            [moves removeAllObjects];
            NSEvent *event = (id)input;
            NSEvent *result = [router routeMouse:event inWindow:window];
            NSArray *wanted = expected ? @[expected] : @[];
            NSCAssert([moves isEqualToArray:wanted] && result == (expected ? nil : event),
                @"Unexpected dispatch for type %lu button %ld, got %@", input.type, input.buttonNumber, moves);
        };
        input.type = NSEventTypeOtherMouseDown;
        input.buttonNumber = 2;
        check(nil);
        input.buttonNumber = 3;
        check(@"GoddardNavigateBack");
        input.buttonNumber = 4;
        check(@"GoddardNavigateForward");
        input.isKeyWindow = NO;
        check(nil);
        input.isKeyWindow = YES;
        input.window = nil;
        check(nil);
        input.window = window;
        input.type = NSEventTypeOtherMouseUp;
        check(nil);
        input.type = NSEventTypeSwipe;
        input.deltaX = 1;
        input.phase = NSEventPhaseChanged;
        check(nil);
        input.phase = NSEventPhaseEnded;
        check(@"GoddardNavigateBack");
        input.deltaX = -1;
        check(@"GoddardNavigateForward");
        input.deltaX = 0;
        check(nil);
        input.type = NSEventTypeScrollWheel;
        input.deltaX = 1;
        check(nil);
    }
}
