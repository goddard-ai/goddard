#import "../native/ComposerTextView.h"

#define CHECK(condition) do { if (!(condition)) { fprintf(stderr, "Failed line %d: %s\n", __LINE__, #condition); return 1; } } while (0)

static void sendCommand(NSString *token, NSDictionary *command) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:command options:0 error:nil];
    [NSNotificationCenter.defaultCenter postNotificationName:
        [@"GoddardComposerCommand." stringByAppendingString:token]
        object:[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]];
}

int main(int argc, const char **argv) {
    @autoreleasepool {
        CHECK(argc == 2 || argc == 3);
        [NSApplication sharedApplication];
        if (NSApp.activationPolicy != NSApplicationActivationPolicyProhibited)
            [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        CHECK(NSApp.activationPolicy == NSApplicationActivationPolicyProhibited);
        NSBundle *bundle = [NSBundle bundleWithPath:[NSString stringWithUTF8String:argv[1]]];
        NSError *error = nil;
        if (![bundle loadAndReturnError:&error]) {
            NSLog(@"Could not load composer editor: %@", error);
            return 1;
        }

        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 480, 160)];
        NSMutableArray *events = [NSMutableArray array];
        id observer = [center addObserverForName:@"GoddardComposerEvent.first" object:nil queue:nil
            usingBlock:^(NSNotification *note) {
                NSData *data = [note.object dataUsingEncoding:NSUTF8StringEncoding];
                [events addObject:[NSJSONSerialization JSONObjectWithData:data options:0 error:nil]];
            }];
        [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"first"}];
        CHECK([events.lastObject[@"kind"] isEqual:@"mounted"]);
        GoddardComposerTextView *view = (id)scroll.documentView;
        CHECK(view && view.fileIcon && !view.editable);
        NSDictionary *paste = @{@"start": @2, @"end": @6, @"revision": @"paste",
                                @"label": @"Logs", @"category": @"Logs"};
        NSDictionary *draft = @{@"text": @"😀logs!", @"pastes": @[paste], @"start": @6, @"end": @6};
        NSDictionary *load = @{@"kind": @"load", @"version": @0, @"draft": draft,
                               @"label": @"Message", @"editable": @YES};
        if (argc == 3) {
            NSData *input = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
            load = [NSJSONSerialization JSONObjectWithData:input options:0 error:nil];
        }
        sendCommand(@"first", load);
        CHECK([events.lastObject[@"kind"] isEqual:@"loaded"]);
        CHECK([events.lastObject[@"version"] isEqual:@1]);
        CHECK(view.editable && [view.string isEqual:@"😀\uFFFC!"]);
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
        view.undoManager.groupsByEvent = NO;
        [view.undoManager beginUndoGrouping];
        [view insertText:@"+" replacementRange:view.selectedRange];
        [view.undoManager endUndoGrouping];
        CHECK([events.lastObject[@"kind"] isEqual:@"changed"]);
        CHECK([events.lastObject[@"version"] isEqual:@2]);
        CHECK([events.lastObject[@"draft"][@"text"] isEqual:@"😀logs+!"]);
        CHECK([events.lastObject[@"draft"][@"pastes"][0][@"category"] isEqual:@"Logs"]);
        sendCommand(@"first", load);
        CHECK([events.lastObject[@"kind"] isEqual:@"conflict"]);
        CHECK([view.string isEqual:@"😀\uFFFC+!"]);
        [view.undoManager undo];
        CHECK([events.lastObject[@"draft"][@"text"] isEqual:@"😀logs!"]);
        [view.undoManager beginUndoGrouping];
        [view setMarkedText:@"に" selectedRange:NSMakeRange(1, 0) replacementRange:view.selectedRange];
        sendCommand(@"first", load);
        CHECK([events.lastObject[@"kind"] isEqual:@"composing"]);
        CHECK(view.hasMarkedText);
        [view insertText:@"日" replacementRange:NSMakeRange(NSNotFound, 0)];
        [view.undoManager endUndoGrouping];
        CHECK([events.lastObject[@"kind"] isEqual:@"changed"]);
        CHECK([events.lastObject[@"draft"][@"text"] containsString:@"日"]);
        [view.undoManager beginUndoGrouping];
        [view setMarkedText:@"仮" selectedRange:NSMakeRange(1, 0) replacementRange:view.selectedRange];
        CHECK(view.hasMarkedText);
        [view unmarkText];
        [view.undoManager endUndoGrouping];
        CHECK([events.lastObject[@"draft"][@"text"] containsString:@"仮"]);
        if (argc == 3) {
            NSData *output = [NSJSONSerialization dataWithJSONObject:events options:0 error:nil];
            [NSFileHandle.fileHandleWithStandardOutput writeData:output];
        }
        sendCommand(@"first", @{@"kind": @"detach"});
        CHECK(!scroll.documentView);
        NSUInteger count = events.count;
        [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"second"}];
        sendCommand(@"first", load);
        CHECK(events.count == count && scroll.documentView != view);
        sendCommand(@"second", load);
        CHECK([[(NSTextView *)scroll.documentView string] isEqual:@"😀\uFFFC!"]);
        sendCommand(@"second", @{@"kind": @"detach"});
        [center removeObserver:observer];
        CHECK(!scroll.window && !NSApp.active);
    }
    return 0;
}
