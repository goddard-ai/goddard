#import <AppKit/AppKit.h>

// AppKit delivers indirect touches to a recognizer on the window's content
// view, even over a child view. Never claim ordinary scrolling or clicks.
@interface GoddardTrackpad : NSGestureRecognizer
@end

@implementation GoddardTrackpad
static GoddardTrackpad *recognizer;

+ (void)load {
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self selector:@selector(start:) name:@"GoddardTrackpadStart" object:nil];
    [center addObserver:self selector:@selector(stop:) name:@"GoddardTrackpadStop" object:nil];
}

+ (void)attach:(NSNotification *)note {
    NSView *view = NSApp.mainWindow.contentView;
    if (!view || recognizer.view == view) return;
    [recognizer.view removeGestureRecognizer:recognizer];
    [view addGestureRecognizer:recognizer];
}

+ (void)start:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (recognizer) return;
        recognizer = [[self alloc] initWithTarget:nil action:nil];
        recognizer.allowedTouchTypes = NSTouchTypeMaskIndirect;
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(attach:)
            name:NSWindowDidBecomeMainNotification object:nil];
        [self attach:nil];
    });
}

+ (void)stop:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSNotificationCenter.defaultCenter removeObserver:self
            name:NSWindowDidBecomeMainNotification object:nil];
        [recognizer.view removeGestureRecognizer:recognizer];
        recognizer = nil;
    });
}

- (void)touchesBeganWithEvent:(NSEvent *)event { [self sample:event]; }
- (void)touchesMovedWithEvent:(NSEvent *)event { [self sample:event]; }
- (void)touchesEndedWithEvent:(NSEvent *)event { [self sample:event]; }
- (void)touchesCancelledWithEvent:(NSEvent *)event { [self sample:event]; }

- (void)sample:(NSEvent *)event {
    if (!self.view.window.isKeyWindow) return;
    NSUInteger touching = [event touchesMatchingPhase:NSTouchPhaseTouching inView:self.view].count;
    NSUInteger began = [event touchesMatchingPhase:NSTouchPhaseBegan inView:self.view].count;
    NSUInteger ended = [event touchesMatchingPhase:NSTouchPhaseEnded inView:self.view].count;
    BOOL cancelled = [event touchesMatchingPhase:NSTouchPhaseCancelled inView:self.view].count > 0;
    if (touching + ended < 3 && !began && !ended && !cancelled) return;
    double x = 0, y = 0;
    if (touching + ended == 3 && !cancelled) {
        for (NSTouch *touch in [event touchesMatchingPhase:NSTouchPhaseTouching | NSTouchPhaseEnded inView:self.view]) {
            x += touch.normalizedPosition.x * touch.deviceSize.width;
            y += touch.normalizedPosition.y * touch.deviceSize.height;
        }
    }
    NSArray *sample = @[@(event.timestamp), @(touching), @(began), @(ended), @(cancelled), @(x / 3), @(y / 3)];
    [NSNotificationCenter.defaultCenter postNotificationName:@"GoddardTrackpadSample" object:sample];
    if (!touching || cancelled) self.state = NSGestureRecognizerStateFailed;
}
@end
