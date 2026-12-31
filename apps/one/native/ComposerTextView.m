#import "ComposerTextView.h"

// NSTextAttachmentCell normally measures an image. Size text chips explicitly
// using the em-based icon slot, gap and edges in waku-ui/src/input.rs.
@interface GoddardPasteCell : NSTextAttachmentCell
@property(strong) NSAttributedString *label;
@property(strong) NSColor *accent;
@property(strong) NSImage *fileIcon;
@end

@implementation GoddardPasteCell
- (NSSize)cellSize {
    NSSize size = self.label.size;
    return NSMakeSize(ceil(size.width + self.font.pointSize * 4 / 3), ceil(size.height));
}

- (NSPoint)cellBaselineOffset {
    return NSMakePoint(0, self.font.descender);
}

- (void)drawWithFrame:(NSRect)frame inView:(NSView *)view {
    NSColor *accent = self.accent;
    [[accent colorWithAlphaComponent:0.12] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:frame xRadius:4 yRadius:4] fill];
    CGFloat em = self.font.pointSize;
    CGFloat x = NSMinX(frame) + em / 6;
    CGFloat icon = em * 0.75;
    NSRect slot = NSMakeRect(x, NSMidY(frame) - icon / 2, icon, icon);
    [self.fileIcon drawInRect:slot fromRect:NSZeroRect operation:NSCompositingOperationSourceOver
        fraction:1 respectFlipped:YES hints:nil];
    [self.label drawAtPoint:NSMakePoint(x + em, NSMidY(frame) - self.label.size.height / 2)];
}
@end

@interface GoddardPasteAttachment : NSTextAttachment
@property(copy) NSString *payload;
@property(copy) NSString *revision;
@end

@implementation GoddardPasteAttachment
@end

@implementation GoddardComposerTextView {
    NSUndoManager *_history;
}

- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.richText = YES;
        self.importsGraphics = NO;
        self.allowsUndo = YES;
        self.usesFontPanel = NO;
        self.usesRuler = NO;
        self.automaticQuoteSubstitutionEnabled = NO;
        self.automaticDashSubstitutionEnabled = NO;
        self.automaticTextReplacementEnabled = NO;
        self.automaticSpellingCorrectionEnabled = NO;
    }
    return self;
}

- (NSUndoManager *)undoManager {
    if (!_history) _history = [NSUndoManager new];
    return _history;
}

- (GoddardPasteAttachment *)attachment:(NSString *)text label:(NSString *)label revision:(NSString *)revision {
    GoddardPasteAttachment *paste = [GoddardPasteAttachment new];
    paste.payload = text;
    paste.revision = revision;
    GoddardPasteCell *cell = [GoddardPasteCell new];
    cell.font = self.font ?: [NSFont systemFontOfSize:NSFont.systemFontSize];
    cell.accent = self.chipAccent ?: NSColor.controlAccentColor;
    cell.fileIcon = self.fileIcon;
    cell.label = [[NSAttributedString alloc] initWithString:label attributes:@{
        NSFontAttributeName: cell.font, NSForegroundColorAttributeName: cell.accent,
    }];
    paste.attachmentCell = cell;
    return paste;
}

- (BOOL)loadText:(NSString *)text pastes:(NSArray<NSDictionary *> *)pastes {
    if (self.hasMarkedText) return NO;
    NSMutableAttributedString *next = [[NSMutableAttributedString alloc] initWithString:text
        attributes:self.typingAttributes];
    NSUInteger limit = text.length;
    // Replace from the end so all input ranges stay in expanded coordinates.
    for (NSDictionary *range in pastes.reverseObjectEnumerator) {
        NSUInteger start = [range[@"start"] unsignedIntegerValue];
        NSUInteger end = [range[@"end"] unsignedIntegerValue];
        NSString *label = range[@"label"], *revision = range[@"revision"];
        if (start >= end || end > limit || !label.length || !revision.length) return NO;
        NSRange slice = NSMakeRange(start, end - start);
        GoddardPasteAttachment *paste = [self attachment:[text substringWithRange:slice]
            label:label revision:revision];
        [next replaceCharactersInRange:slice withAttributedString:
            [NSAttributedString attributedStringWithAttachment:paste]];
        limit = start;
    }
    [self breakUndoCoalescing];
    [self.undoManager removeAllActions];
    [self.textStorage setAttributedString:next];
    self.selectedRange = NSMakeRange(next.length, 0);
    return YES;
}

// AppKit restores replaced text but collapses its selection. Register before
// insertion so selection runs last on undo, and rearm it on every redo.
- (void)restoreSelectionOnUndo:(NSRange)selected {
    [self.undoManager registerUndoWithTarget:self handler:^(GoddardComposerTextView *view) {
        view.selectedRange = selected;
        [view.undoManager registerUndoWithTarget:view handler:^(GoddardComposerTextView *editor) {
            [editor restoreSelectionOnUndo:selected];
        }];
    }];
}

- (BOOL)insertPaste:(NSString *)text label:(NSString *)label revision:(NSString *)revision {
    if (!self.editable || self.hasMarkedText || !text.length || !label.length || !revision.length)
        return NO;
    GoddardPasteAttachment *paste = [self attachment:text label:label revision:revision];
    NSRange selected = self.selectedRange;
    [self breakUndoCoalescing];
    [self restoreSelectionOnUndo:selected];
    [self insertText:[NSAttributedString attributedStringWithAttachment:paste] replacementRange:selected];
    [self breakUndoCoalescing];
    return selected.location < self.string.length &&
        [self.textStorage attribute:NSAttachmentAttributeName atIndex:selected.location effectiveRange:NULL] == paste;
}

// Walk attribute runs, never treating a literal object replacement character
// in user text as a paste. Undo restores the attachment and its revision.
- (void)enumeratePastes:(NSRange)range usingBlock:(void (^)(GoddardPasteAttachment *, NSUInteger))block {
    [self.textStorage enumerateAttribute:NSAttachmentAttributeName inRange:range options:0
        usingBlock:^(id value, NSRange run, BOOL *stop) {
            if (![value isKindOfClass:GoddardPasteAttachment.class]) return;
            for (NSUInteger i = run.location; i < NSMaxRange(run); i++) block(value, i);
        }];
}

- (NSDictionary *)draftSnapshot {
    NSMutableString *text = [NSMutableString string];
    NSMutableArray *pastes = [NSMutableArray array];
    NSString *storage = self.string;
    NSRange selection = self.selectedRange;
    __block NSUInteger start = selection.location, end = NSMaxRange(selection), cursor = 0;
    [self enumeratePastes:NSMakeRange(0, storage.length) usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
        [text appendString:[storage substringWithRange:NSMakeRange(cursor, index - cursor)]];
        NSUInteger offset = text.length;
        [text appendString:paste.payload];
        [pastes addObject:@{@"start": @(offset), @"end": @(text.length), @"revision": paste.revision}];
        if (index < selection.location) start += paste.payload.length - 1;
        if (index < NSMaxRange(selection)) end += paste.payload.length - 1;
        cursor = index + 1;
    }];
    [text appendString:[storage substringFromIndex:cursor]];
    return @{@"text": text, @"pastes": pastes, @"start": @(start), @"end": @(end)};
}

- (void)selectExpandedRange:(NSRange)selection {
    __block NSUInteger start = selection.location, end = NSMaxRange(selection);
    [self enumeratePastes:NSMakeRange(0, self.string.length) usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
        NSUInteger delta = paste.payload.length - 1;
        if (start > index)
            start = start <= index + delta ? index + (selection.length == 0) : start - delta;
        if (end > index)
            end = end <= index + delta ? index + 1 : end - delta;
    }];
    if (end <= self.string.length) self.selectedRange = NSMakeRange(start, end - start);
}

// Rich text is an internal representation. External copies receive GPUI's
// pasted_text_blockquote fallback instead of RTF or an attachment archive.
- (NSArray<NSPasteboardType> *)writablePasteboardTypes {
    return @[NSPasteboardTypeString];
}

- (BOOL)writeSelectionToPasteboard:(NSPasteboard *)board types:(NSArray<NSPasteboardType> *)types {
    NSRange selection = self.selectedRange;
    if (!selection.length || ![types containsObject:NSPasteboardTypeString]) return NO;
    NSString *storage = self.string;
    NSMutableString *output = [NSMutableString string];
    __block NSUInteger cursor = selection.location;
    [self enumeratePastes:selection usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
        [output appendString:[storage substringWithRange:NSMakeRange(cursor, index - cursor)]];
        [output appendString:@"\n\n> **Pasted text**\n>\n> "];
        [output appendString:[paste.payload stringByReplacingOccurrencesOfString:@"\n" withString:@"\n> "]];
        [output appendString:@"\n\n"];
        cursor = index + 1;
    }];
    [output appendString:[storage substringWithRange:NSMakeRange(cursor, NSMaxRange(selection) - cursor)]];
    [board clearContents];
    return [board setString:output forType:NSPasteboardTypeString];
}

- (NSArray<NSPasteboardType> *)readablePasteboardTypes {
    return @[NSPasteboardTypeString];
}
@end
