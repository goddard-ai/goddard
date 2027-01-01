#import "../native/ComposerTextView.h"

@interface GoddardComposerTextView (HostChecks)
- (void)hoverAtPoint:(NSPoint)point;
- (BOOL)activatePasteAtPoint:(NSPoint)point doubleClick:(BOOL)doubleClick;
- (BOOL)openPasteAtPoint:(NSPoint)point;
- (void)openSelectedPaste:(id)sender;
- (BOOL)forwardClipboardAction:(NSString *)action;
@end

#define CHECK(condition) do { if (!(condition)) { fprintf(stderr, "Failed line %d: %s\n", __LINE__, #condition); return 1; } } while (0)

static void sendCommand(NSString *token, NSDictionary *command) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:command options:0 error:nil];
    [NSNotificationCenter.defaultCenter postNotificationName:
        [@"GoddardComposerCommand." stringByAppendingString:token]
        object:[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]];
}

// Deliver directly to this offscreen view. Never post to the application.
static void pressKey(NSTextView *view, unsigned short code, NSEventModifierFlags flags) {
    NSString *text = code == 48 ? @"\t" : code == 51 ? @"\x7f" : @"\r";
    [view keyDown:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:flags timestamp:0 windowNumber:0 context:nil characters:text
        charactersIgnoringModifiers:text isARepeat:NO keyCode:code]];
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
                               @"label": @"Message", @"editable": @YES, @"pairs": @[@"[]"]};
        NSDictionary *commands = nil;
        if (argc == 3) {
            NSData *input = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
            commands = [NSJSONSerialization JSONObjectWithData:input options:0 error:nil];
            load = commands[@"load"];
        }
        sendCommand(@"first", load);
        CHECK([events.lastObject[@"kind"] isEqual:@"loaded"]);
        CHECK([events.lastObject[@"version"] isEqual:@1]);
        CHECK(view.editable && [view.string isEqual:@"😀\uFFFC!"]);
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
        NSRange glyph = [view.layoutManager glyphRangeForCharacterRange:NSMakeRange(2, 1)
            actualCharacterRange:NULL];
        NSRect rect = [view.layoutManager boundingRectForGlyphRange:glyph inTextContainer:view.textContainer];
        NSPoint origin = view.textContainerOrigin;
        CGFloat y = origin.y + NSMidY(rect);
        NSPoint middle = NSMakePoint(origin.x + NSMidX(rect), y);
        NSPoint outside = NSMakePoint(origin.x + NSMaxX(rect) + 50, y);
        [view hoverAtPoint:middle];
        [view hoverAtPoint:outside];
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.55]];
        CHECK([events.lastObject[@"kind"] isEqual:@"loaded"]);
        [view hoverAtPoint:middle];
        CHECK([events.lastObject[@"kind"] isEqual:@"loaded"]);
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.55]];
        CHECK([events.lastObject[@"kind"] isEqual:@"preview"]);
        CHECK([events.lastObject[@"revision"] isEqual:@"paste"]);
        CHECK(events.lastObject[@"x"] && events.lastObject[@"y"] && !events.lastObject[@"text"]);
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
        NSUInteger visibleCount = events.count;
        [view hoverAtPoint:NSMakePoint(middle.x + 1, middle.y)];
        CHECK(events.count == visibleCount);
        [view hoverAtPoint:outside];
        CHECK([events.lastObject[@"kind"] isEqual:@"hidePreview"]);
        CHECK(![view openPasteAtPoint:NSMakePoint(origin.x + NSMaxX(rect) + 50, y)]);
        CHECK([view openPasteAtPoint:NSMakePoint(origin.x + NSMinX(rect) + 1, y)]);
        CHECK([events.lastObject[@"kind"] isEqual:@"openPaste"]);
        CHECK([events.lastObject[@"revision"] isEqual:load[@"draft"][@"pastes"][0][@"revision"]]);
        CHECK([events.lastObject[@"start"] isEqual:@2]);
        CHECK([view openPasteAtPoint:NSMakePoint(origin.x + NSMaxX(rect) - 1, y)]);
        CHECK([events.lastObject[@"start"] isEqual:@6]);
        view.selectedRange = NSMakeRange(2, 1);
        [view openSelectedPaste:nil];
        CHECK([events.lastObject[@"kind"] isEqual:@"openPaste"]);
        CHECK([events.lastObject[@"end"] isEqual:@6]);
        CHECK([view activatePasteAtPoint:NSMakePoint(origin.x + NSMidX(rect), y) doubleClick:YES]);
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(2, 1)));
        if (argc == 3) {
            CHECK([events.lastObject[@"kind"] isEqual:@"editPaste"]);
            CHECK([events.lastObject[@"revision"] isEqual:@"paste"]);
            CHECK([events.lastObject[@"bottom"] doubleValue] > [events.lastObject[@"top"] doubleValue]);
            CHECK(!events.lastObject[@"text"]);
        } else CHECK([events.lastObject[@"kind"] isEqual:@"openPaste"]);
        view.selectedRange = NSMakeRange(3, 0);
        sendCommand(@"first", @{@"kind": @"picker", @"visible": @YES});
        pressKey(view, 48, 0);
        CHECK([events.lastObject[@"kind"] isEqual:@"picker"]);
        CHECK([events.lastObject[@"key"] isEqual:@"Tab"]);
        CHECK([events.lastObject[@"start"] isEqual:@6]);
        sendCommand(@"first", @{@"kind": @"picker", @"visible": @NO});
        view.selectedRange = NSMakeRange(2, 1);
        CHECK([view forwardClipboardAction:@"cut"]);
        CHECK([events.lastObject[@"kind"] isEqual:@"cut"]);
        CHECK([events.lastObject[@"start"] isEqual:@2] && [events.lastObject[@"end"] isEqual:@6]);
        view.selectedRange = NSMakeRange(3, 0);
        CHECK(![view forwardClipboardAction:@"copy"]);
        CHECK([view forwardClipboardAction:@"paste"]);
        CHECK([events.lastObject[@"kind"] isEqual:@"paste"]);
        view.undoManager.groupsByEvent = NO;
        [view.undoManager beginUndoGrouping];
        [view insertText:@"+" replacementRange:view.selectedRange];
        [view.undoManager endUndoGrouping];
        CHECK([events.lastObject[@"kind"] isEqual:@"changed"]);
        CHECK([events.lastObject[@"version"] isEqual:@2]);
        CHECK([events.lastObject[@"draft"][@"text"] isEqual:@"😀logs+!"]);
        CHECK([events.lastObject[@"draft"][@"pastes"][0][@"category"] isEqual:@"Logs"]);
        NSRange caret = view.selectedRange;
        sendCommand(@"first", @{@"kind": @"relabel", @"revision": @"expired",
            @"category": @"Code", @"label": @"Code"});
        CHECK([view.draftSnapshot[@"pastes"][0][@"category"] isEqual:@"Logs"]);
        sendCommand(@"first", @{@"kind": @"relabel", @"revision": @"paste",
            @"category": @"Requirements", @"label": @"Requirements"});
        CHECK([view.draftSnapshot[@"pastes"][0][@"category"] isEqual:@"Requirements"]);
        CHECK(NSEqualRanges(view.selectedRange, caret));
        CHECK(view.undoManager.canUndo);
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
        pressKey(view, 36, NSEventModifierFlagCommand);
        CHECK([events.lastObject[@"kind"] isEqual:@"return"]);
        CHECK([events.lastObject[@"metaKey"] boolValue]);
        if (argc == 3) {
            sendCommand(@"first", commands[@"listLoad"]);
            CHECK([view.string isEqual:@"8. \uFFFC\n9. \uFFFC\n10. tail"]);
            [view.undoManager beginUndoGrouping];
            pressKey(view, 36, NSEventModifierFlagShift);
            [view.undoManager endUndoGrouping];
            CHECK([view.string isEqual:@"8. \uFFFC\n9. \n10. \uFFFC\n11. tail"]);
            CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(8, 0)));
            CHECK([events.lastObject[@"draft"][@"pastes"][1][@"revision"] isEqual:@"two"]);
            [view.undoManager undo];
            CHECK([view.string isEqual:@"8. \uFFFC\n9. \uFFFC\n10. tail"]);
            CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(4, 0)));
            sendCommand(@"first", @{@"kind": @"select", @"version": @8, @"start": @3, @"end": @7});
            CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 1)));
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, false);
            CHECK([events.lastObject[@"kind"] isEqual:@"selection"]);
            pressKey(view, 36, 0);
            CHECK([events.lastObject[@"kind"] isEqual:@"return"]);
            CHECK(![events.lastObject[@"metaKey"] boolValue]);
            CHECK([events.lastObject[@"start"] isEqual:@3] && [events.lastObject[@"end"] isEqual:@7]);
            [view.undoManager beginUndoGrouping];
            pressKey(view, 36, NSEventModifierFlagControl);
            [view.undoManager endUndoGrouping];
            CHECK([view.string isEqual:@"8. \n\n9. \uFFFC\n10. tail"]);
            sendCommand(@"first", commands[@"bulletLoad"]);
            [view.undoManager beginUndoGrouping];
            pressKey(view, 48, 0);
            [view.undoManager endUndoGrouping];
            CHECK([view.string isEqual:@"- item\n  - "]);
            sendCommand(@"first", commands[@"outdent"]);
            [view.undoManager beginUndoGrouping];
            pressKey(view, 48, NSEventModifierFlagShift);
            [view.undoManager endUndoGrouping];
            CHECK([view.string isEqual:@"- item\n- "]);
            sendCommand(@"first", commands[@"backspace"]);
            [view.undoManager beginUndoGrouping];
            pressKey(view, 51, 0);
            [view.undoManager endUndoGrouping];
            CHECK([view.string isEqual:@"- item"]);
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
        GoddardComposerTextView *second = (id)scroll.documentView;
        if (commands) CHECK([load[@"pairs"] count] == 6);
        NSMutableArray *changes = [NSMutableArray array];
        id edits = [center addObserverForName:@"GoddardComposerEvent.second" object:nil queue:nil
            usingBlock:^(NSNotification *note) {
                NSData *data = [note.object dataUsingEncoding:NSUTF8StringEncoding];
                NSDictionary *event = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
                if ([event[@"kind"] isEqual:@"changed"]) [changes addObject:event[@"draft"]];
            }];
        for (NSString *pair in load[@"pairs"]) {
            for (NSUInteger i = 0; i < 2; i++) {
                NSString *typed = [pair substringWithRange:NSMakeRange(i, 1)];
                NSString *wrapped = [NSString stringWithFormat:@"😀%@logs!%@",
                    [pair substringToIndex:1], [pair substringFromIndex:1]];
                second.selectedRange = NSMakeRange(2, 2);
                NSUInteger before = changes.count;
                [second.undoManager beginUndoGrouping];
                [second keyDown:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
                    modifierFlags:i ? NSEventModifierFlagOption : NSEventModifierFlagShift
                    timestamp:0 windowNumber:0 context:nil characters:typed
                    charactersIgnoringModifiers:@"9" isARepeat:NO keyCode:25]];
                [second.undoManager endUndoGrouping];
                CHECK(changes.count == before + 1);
                CHECK([changes.lastObject[@"text"] isEqual:wrapped]);
                CHECK([changes.lastObject[@"start"] isEqual:@3] && [changes.lastObject[@"end"] isEqual:@8]);
                CHECK([second.draftSnapshot[@"text"] isEqual:wrapped]);
                CHECK([second.draftSnapshot[@"pastes"][0][@"revision"] isEqual:@"paste"]);
                CHECK([second.draftSnapshot[@"pastes"][0][@"start"] isEqual:@3]);
                CHECK(NSEqualRanges(second.selectedRange, NSMakeRange(3, 2)));
                [second.undoManager undo];
                CHECK([second.draftSnapshot[@"text"] isEqual:@"😀logs!"]);
                CHECK(NSEqualRanges(second.selectedRange, NSMakeRange(2, 2)));
                [second.undoManager redo];
                CHECK([second.draftSnapshot[@"text"] isEqual:wrapped]);
                CHECK(NSEqualRanges(second.selectedRange, NSMakeRange(3, 2)));
                [second.undoManager undo];
            }
        }
        [center removeObserver:edits];
        sendCommand(@"second", @{@"kind": @"detach"});
        [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"cut"}];
        GoddardComposerTextView *cut = (id)scroll.documentView;
        NSDictionary *other = @{@"start": @7, @"end": @11, @"revision": @"other", @"label": @"Info"};
        sendCommand(@"cut", @{@"kind": @"load", @"version": @0, @"editable": @YES,
            @"draft": @{@"text": @"😀logs!info", @"pastes": @[paste, other], @"start": @11, @"end": @11}});
        cut.undoManager.groupsByEvent = NO;
        [cut.undoManager beginUndoGrouping];
        [cut insertText:@"+" replacementRange:cut.selectedRange];
        [cut.undoManager endUndoGrouping];
        NSDictionary *remove = @{@"kind": @"finishCut", @"version": @2, @"start": @2, @"end": @7};
        cut.selectedRange = NSMakeRange(4, 1);
        sendCommand(@"cut", remove);
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀logs!info+"]);
        cut.selectedRange = NSMakeRange(2, 2);
        sendCommand(@"cut", @{@"kind": @"finishCut", @"version": @1, @"start": @2, @"end": @7});
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀logs!info+"]);
        [cut.undoManager beginUndoGrouping];
        sendCommand(@"cut", remove);
        [cut.undoManager endUndoGrouping];
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀info+"]);
        CHECK([cut.draftSnapshot[@"pastes"][0][@"revision"] isEqual:@"other"]);
        CHECK(NSEqualRanges(cut.selectedRange, NSMakeRange(2, 0)));
        [cut.undoManager undo];
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀logs!info+"]);
        CHECK([cut.draftSnapshot[@"pastes"][0][@"revision"] isEqual:@"paste"]);
        CHECK(NSEqualRanges(cut.selectedRange, NSMakeRange(2, 2)));
        [cut.undoManager undo];
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀logs!info"]);
        [cut.undoManager redo];
        [cut.undoManager redo];
        CHECK([cut.draftSnapshot[@"text"] isEqual:@"😀info+"]);
        CHECK(NSEqualRanges(cut.selectedRange, NSMakeRange(2, 0)));
        sendCommand(@"cut", @{@"kind": @"detach"});
        [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"insert"}];
        sendCommand(@"insert", load);
        GoddardComposerTextView *insert = (id)scroll.documentView;
        insert.undoManager.groupsByEvent = NO;
        [insert.undoManager beginUndoGrouping];
        sendCommand(@"insert", @{@"kind": @"insertPaste", @"version": @1, @"start": @6, @"end": @6,
            @"text": @"abc", @"pastes": @[]});
        [insert.undoManager endUndoGrouping];
        CHECK([insert.draftSnapshot[@"text"] isEqual:@"😀logsabc!"]);
        CHECK(NSEqualRanges(insert.selectedRange, NSMakeRange(6, 0)));
        NSDictionary *replace = @{@"kind": @"insertPaste", @"version": @2, @"start": @6, @"end": @9,
            @"text": @"😀logs!info", @"pastes": @[
                @{@"start": @2, @"end": @6, @"label": @"Logs", @"category": @"Logs", @"revision": @"fresh"},
                other
            ]};
        sendCommand(@"insert", replace);
        CHECK([insert.draftSnapshot[@"text"] isEqual:@"😀logsabc!"]);
        insert.selectedRange = NSMakeRange(3, 3);
        [insert.undoManager beginUndoGrouping];
        sendCommand(@"insert", replace);
        [insert.undoManager endUndoGrouping];
        CHECK([insert.string isEqual:@"😀\uFFFC😀\uFFFC!\uFFFC!"]);
        CHECK([insert.draftSnapshot[@"text"] isEqual:@"😀logs😀logs!info!"]);
        CHECK([insert.draftSnapshot[@"pastes"][1][@"revision"] isEqual:@"fresh"]);
        CHECK([insert.draftSnapshot[@"pastes"][1][@"category"] isEqual:@"Logs"]);
        CHECK([insert.draftSnapshot[@"pastes"][2][@"start"] isEqual:@13]);
        CHECK(NSEqualRanges(insert.selectedRange, NSMakeRange(8, 0)));
        [insert.undoManager undo];
        CHECK([insert.draftSnapshot[@"text"] isEqual:@"😀logsabc!"]);
        CHECK(NSEqualRanges(insert.selectedRange, NSMakeRange(3, 3)));
        [insert.undoManager undo];
        CHECK([insert.draftSnapshot[@"text"] isEqual:@"😀logs!"]);
        [insert.undoManager redo];
        [insert.undoManager redo];
        CHECK([insert.draftSnapshot[@"pastes"][1][@"revision"] isEqual:@"fresh"]);
        CHECK(NSEqualRanges(insert.selectedRange, NSMakeRange(8, 0)));
        sendCommand(@"insert", @{@"kind": @"detach"});
        [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"edit"}];
        sendCommand(@"edit", @{@"kind": @"load", @"version": @0, @"editable": @YES, @"canEditPaste": @YES,
            @"draft": @{@"text": @"😀logs!info", @"pastes": @[paste, other], @"start": @11, @"end": @11}});
        GoddardComposerTextView *edit = (id)scroll.documentView;
        edit.undoManager.groupsByEvent = NO;
        [edit.undoManager beginUndoGrouping];
        [edit insertText:@"+" replacementRange:edit.selectedRange];
        [edit.undoManager endUndoGrouping];
        NSMutableDictionary *change = [@{@"kind": @"replacePaste", @"version": @1, @"revision": @"paste",
            @"text": @"new", @"nextRevision": @"updated", @"label": @"Pasted text"} mutableCopy];
        sendCommand(@"edit", change);
        change[@"version"] = @2;
        change[@"revision"] = @"missing";
        sendCommand(@"edit", change);
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀logs!info+"]);
        change[@"revision"] = @"paste";
        [edit.undoManager beginUndoGrouping];
        sendCommand(@"edit", change);
        [edit.undoManager endUndoGrouping];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀new!info+"]);
        CHECK([edit.draftSnapshot[@"pastes"][0][@"revision"] isEqual:@"updated"]);
        CHECK(!edit.draftSnapshot[@"pastes"][0][@"category"]);
        CHECK(NSEqualRanges(edit.selectedRange, NSMakeRange(3, 0)));
        [edit.undoManager undo];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀logs!info+"]);
        CHECK([edit.draftSnapshot[@"pastes"][0][@"category"] isEqual:@"Logs"]);
        CHECK(NSEqualRanges(edit.selectedRange, NSMakeRange(6, 0)));
        [edit.undoManager undo];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀logs!info"]);
        [edit.undoManager redo];
        [edit.undoManager redo];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀new!info+"]);
        [edit.undoManager beginUndoGrouping];
        sendCommand(@"edit", @{@"kind": @"replacePaste", @"version": @7, @"revision": @"updated", @"text": @""});
        [edit.undoManager endUndoGrouping];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀!info+"]);
        CHECK([edit.draftSnapshot[@"pastes"][0][@"revision"] isEqual:@"other"]);
        [edit.undoManager undo];
        CHECK([edit.draftSnapshot[@"text"] isEqual:@"😀new!info+"]);
        sendCommand(@"edit", @{@"kind": @"detach"});
        if (commands) {
            [center postNotificationName:@"GoddardComposerMount" object:scroll userInfo:@{@"token": @"list"}];
            NSMutableDictionary *listLoad = [commands[@"listLoad"] mutableCopy];
            listLoad[@"version"] = @0;
            sendCommand(@"list", listLoad);
            GoddardComposerTextView *list = (id)scroll.documentView;
            list.undoManager.groupsByEvent = NO;
            [list.undoManager beginUndoGrouping];
            pressKey(list, 36, NSEventModifierFlagShift);
            [list.undoManager endUndoGrouping];
            [list.undoManager undo];
            [list.undoManager redo];
            CHECK([list.string isEqual:@"8. \uFFFC\n9. \n10. \uFFFC\n11. tail"]);
            CHECK(NSEqualRanges(list.selectedRange, NSMakeRange(8, 0)));
            CHECK([list.draftSnapshot[@"pastes"][1][@"revision"] isEqual:@"two"]);
            CHECK([list.draftSnapshot[@"start"] isEqual:@11]);
            [list.undoManager beginUndoGrouping];
            [list insertText:@"next" replacementRange:list.selectedRange];
            [list.undoManager endUndoGrouping];
            CHECK([list.draftSnapshot[@"text"] isEqual:@"8. logs\n9. next\n10. info\n11. tail"]);
            sendCommand(@"list", @{@"kind": @"detach"});
        }
        [center removeObserver:observer];
        CHECK(!scroll.window && !NSApp.active);
    }
    return 0;
}
