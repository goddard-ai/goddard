#import "../native/ComposerTextView.h"

#define CHECK(condition) do { if (!(condition)) { fprintf(stderr, "Failed line %d: %s\n", __LINE__, #condition); return 1; } } while (0)

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        if (NSApp.activationPolicy != NSApplicationActivationPolicyProhibited)
            [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        CHECK(NSApp.activationPolicy == NSApplicationActivationPolicyProhibited);
        GoddardComposerTextView *view = [[GoddardComposerTextView alloc] initWithFrame:NSMakeRect(0, 0, 480, 160)];
        view.undoManager.groupsByEvent = NO;
        view.string = @"😀old tail";
        view.selectedRange = NSMakeRange(2, 3);
        NSString *payload = @"alpha\nbeta";
        [view.undoManager beginUndoGrouping];
        CHECK([view insertPaste:payload label:@"Pasted text (2 lines)" revision:@"first"]);
        [view.undoManager endUndoGrouping];
        CHECK([view.string isEqual:@"😀\uFFFC tail"]);
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
        NSTextAttachment *chip = [view.textStorage attribute:NSAttachmentAttributeName
            atIndex:2 effectiveRange:NULL];
        CHECK(chip.attachmentCell.cellSize.width > 0 && chip.attachmentCell.cellSize.height > 0);
        NSDictionary *inserted = view.draftSnapshot;
        CHECK([inserted[@"text"] isEqual:@"😀alpha\nbeta tail"]);
        CHECK([inserted[@"start"] unsignedIntegerValue] == 12);
        CHECK([inserted[@"end"] unsignedIntegerValue] == 12);
        for (int i = 0; i < 2; i++) {
            [view.undoManager undo];
            CHECK([view.string isEqual:@"😀old tail"]);
            CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(2, 3)));
            [view.undoManager redo];
            CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
            CHECK([view.draftSnapshot[@"pastes"] isEqual:inserted[@"pastes"]]);
        }

        [view selectExpandedRange:NSMakeRange(4, 2)];
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(2, 1)));
        NSPasteboard *board = [NSPasteboard pasteboardWithUniqueName];
        @try {
            CHECK([view writeSelectionToPasteboard:board types:view.writablePasteboardTypes]);
            CHECK([[board stringForType:NSPasteboardTypeString] isEqual:@"\n\n> **Pasted text**\n>\n> alpha\n> beta\n\n"]);
            CHECK(![board.types containsObject:NSPasteboardTypeRTFD]);
            [board clearContents];
            [board setString:@"é" forType:NSPasteboardTypeString];
            [view selectExpandedRange:NSMakeRange(12, 0)];
            [view.undoManager beginUndoGrouping];
            CHECK([view readSelectionFromPasteboard:board]);
            [view.undoManager endUndoGrouping];
            CHECK([view.draftSnapshot[@"text"] isEqual:@"😀alpha\nbetaé tail"]);
        } @finally {
            [board releaseGlobally];
        }

        [view selectExpandedRange:NSMakeRange(2, 0)];
        [view.undoManager beginUndoGrouping];
        [view setMarkedText:@"に" selectedRange:NSMakeRange(1, 0) replacementRange:NSMakeRange(NSNotFound, 0)];
        CHECK(view.hasMarkedText);
        CHECK(![view loadText:@"stale" pastes:@[]]);
        CHECK(![view insertPaste:payload label:@"Pasted text" revision:@"blocked"]);
        [view insertText:@"日" replacementRange:NSMakeRange(NSNotFound, 0)];
        [view.undoManager endUndoGrouping];
        CHECK(!view.hasMarkedText);
        CHECK([view.draftSnapshot[@"text"] isEqual:@"😀日alpha\nbetaé tail"]);
        CHECK([view.draftSnapshot[@"pastes"][0][@"start"] unsignedIntegerValue] == 3);
        // Read the same labeled ranges produced by the TypeScript composer.
        NSData *input = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
        NSDictionary *draft = [NSJSONSerialization JSONObjectWithData:input options:0 error:nil];
        NSArray *pastes = draft[@"pastes"];
        CHECK(pastes.count == 2);
        CHECK([view loadText:draft[@"text"] pastes:pastes]);
        CHECK(!view.undoManager.canUndo);
        CHECK(![view loadText:draft[@"text"] pastes:pastes.reverseObjectEnumerator.allObjects]);
        CHECK([view.string isEqual:@"😀\uFFFC\uFFFC!"]);
        CHECK([view.draftSnapshot[@"text"] isEqual:draft[@"text"]]);
        [view selectExpandedRange:NSMakeRange([pastes[0][@"end"] unsignedIntegerValue], 0)];
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(3, 0)));
        [view.undoManager beginUndoGrouping];
        [view deleteBackward:nil];
        [view.undoManager endUndoGrouping];
        CHECK([view.string isEqual:@"😀\uFFFC!"]);
        CHECK([view.draftSnapshot[@"pastes"][0][@"revision"] isEqual:pastes[1][@"revision"]]);
        [view.undoManager undo];
        CHECK([view.string isEqual:@"😀\uFFFC\uFFFC!"]);
        [view selectExpandedRange:NSMakeRange(2, [pastes[1][@"end"] unsignedIntegerValue] - 2)];
        CHECK(NSEqualRanges(view.selectedRange, NSMakeRange(2, 2)));
        CHECK(view.window == nil && !NSApp.active);
        // GPUI stores legacy (non-UTI) types directly on NSPasteboard.
        // Exercise the same calls as the One macOS clipboard adapter.
        NSDictionary *clip = draft[@"clipboard"];
        NSDictionary *received;
        board = [NSPasteboard pasteboardWithUniqueName];
        @try {
            [board clearContents];
            NSData *checksum = [[NSData alloc] initWithBase64EncodedString:clip[@"checksum"] options:0];
            CHECK([board setString:clip[@"fallback"] forType:NSPasteboardTypeString]);
            CHECK([board setData:checksum forType:@"zed-text-hash"]);
            CHECK([board setData:[clip[@"metadata"] dataUsingEncoding:NSUTF8StringEncoding] forType:@"zed-metadata"]);
            CHECK([board.types containsObject:@"zed-metadata"]);
            received = @{
                @"fallback": [board stringForType:NSPasteboardTypeString],
                @"metadata": [[NSString alloc] initWithData:[board dataForType:@"zed-metadata"] encoding:NSUTF8StringEncoding],
                @"checksum": [[board dataForType:@"zed-text-hash"] base64EncodedStringWithOptions:0],
            };
        } @finally {
            [board releaseGlobally];
        }
        NSDictionary *output = @{@"clipboard": received, @"snapshot": view.draftSnapshot};
        NSData *result = [NSJSONSerialization dataWithJSONObject:output options:0 error:nil];
        CHECK(result != nil);
        [NSFileHandle.fileHandleWithStandardOutput writeData:result];
    }
    return 0;
}
