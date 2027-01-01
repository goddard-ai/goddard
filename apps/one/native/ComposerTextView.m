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
@property(copy) NSString *category;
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

- (NSAttributedString *)attributedText:(NSString *)text pastes:(NSArray<NSDictionary *> *)pastes {
    NSMutableDictionary *attributes = self.typingAttributes.mutableCopy;
    [attributes removeObjectForKey:NSAttachmentAttributeName];
    NSMutableAttributedString *next = [[NSMutableAttributedString alloc] initWithString:text
        attributes:attributes];
    NSUInteger limit = text.length;
    // Replace from the end so all input ranges stay in expanded coordinates.
    for (NSDictionary *range in pastes.reverseObjectEnumerator) {
        NSUInteger start = [range[@"start"] unsignedIntegerValue];
        NSUInteger end = [range[@"end"] unsignedIntegerValue];
        NSString *label = range[@"label"], *revision = range[@"revision"];
        if (start >= end || end > limit || !label.length || !revision.length) return nil;
        NSRange slice = NSMakeRange(start, end - start);
        GoddardPasteAttachment *paste = [self attachment:[text substringWithRange:slice]
            label:label revision:revision];
        paste.category = range[@"category"];
        [next replaceCharactersInRange:slice withAttributedString:
            [NSAttributedString attributedStringWithAttachment:paste]];
        limit = start;
    }
    return next;
}

- (BOOL)loadText:(NSString *)text pastes:(NSArray<NSDictionary *> *)pastes {
    if (self.hasMarkedText) return NO;
    NSAttributedString *next = [self attributedText:text pastes:pastes];
    if (!next) return NO;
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
        NSMutableDictionary *record = [@{@"start": @(offset), @"end": @(text.length),
                                         @"revision": paste.revision} mutableCopy];
        if (paste.category) record[@"category"] = paste.category;
        [pastes addObject:record];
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

// One owns the NSScrollView handle. Keep each editor and its undo stack
// local to that view. A detached visit cannot update a subsequent mount.
@interface GoddardComposerHost : GoddardComposerTextView
@property(copy) NSString *token;
@property NSUInteger version;
@property BOOL updating;
@property(copy) NSDictionary *bindings;
@property(copy) NSArray<NSString *> *pairs;
@property NSUInteger selectionTicket;
@property BOOL pickerVisible;
@property BOOL canEditPaste;
@property(strong) NSTrackingArea *pasteTracking;
@property(copy) NSString *hoverRevision;
@property NSPoint hoverPoint;
@property BOOL previewVisible;
@end

@implementation GoddardComposerHost
+ (void)load {
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(mount:)
        name:@"GoddardComposerMount" object:nil];
}

+ (void)mount:(NSNotification *)notification {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{ [self mount:notification]; });
        return;
    }
    NSScrollView *scroll = notification.object;
    NSString *token = notification.userInfo[@"token"];
    if (![scroll isKindOfClass:NSScrollView.class] || ![token isKindOfClass:NSString.class] ||
        !token.length || scroll.documentView) return;
    scroll.drawsBackground = NO;
    scroll.borderType = NSNoBorder;
    scroll.hasVerticalScroller = YES;
    scroll.autohidesScrollers = YES;
    scroll.scrollerStyle = NSScrollerStyleOverlay;
    GoddardComposerHost *view = [[self alloc] initWithFrame:scroll.contentView.bounds];
    view.token = token;
    view.editable = NO;
    view.drawsBackground = NO;
    view.textContainerInset = NSZeroSize;
    view.textContainer.lineFragmentPadding = 0;
    view.minSize = NSZeroSize;
    view.maxSize = NSMakeSize(CGFLOAT_MAX, CGFLOAT_MAX);
    view.horizontallyResizable = NO;
    view.verticallyResizable = YES;
    view.autoresizingMask = NSViewWidthSizable;
    view.textContainer.widthTracksTextView = YES;
    view.textContainer.heightTracksTextView = NO;
    view.fileIcon = [[NSBundle bundleForClass:self] imageForResource:@"file"];
    scroll.documentView = view;
    view.pasteTracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingInVisibleRect | NSTrackingMouseMoved | NSTrackingMouseEnteredAndExited | NSTrackingActiveInKeyWindow
        owner:view userInfo:nil];
    [view addTrackingArea:view.pasteTracking];
    scroll.contentView.postsBoundsChangedNotifications = YES;
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(cancelHover:)
        name:NSViewBoundsDidChangeNotification object:scroll.contentView];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(cancelHover:)
        name:NSWindowDidResignKeyNotification object:nil];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(receive:)
        name:[@"GoddardComposerCommand." stringByAppendingString:token] object:nil];
    for (NSNotificationName name in @[NSUndoManagerDidUndoChangeNotification, NSUndoManagerDidRedoChangeNotification])
        [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(historyChanged:)
            name:name object:view.undoManager];
    [NSNotificationCenter.defaultCenter addObserver:view selector:@selector(selectionChanged:)
        name:NSTextViewDidChangeSelectionNotification object:view];
    [view publish:@"mounted"];
}

- (void)publish:(NSString *)kind {
    [self publish:kind details:nil];
}

- (void)publish:(NSString *)kind details:(NSDictionary *)details {
    if (!self.token) return;
    NSMutableDictionary *event = [@{@"kind": kind, @"version": @(self.version)} mutableCopy];
    if (details) [event addEntriesFromDictionary:details];
    if ([kind isEqual:@"changed"] || [kind isEqual:@"conflict"] || [kind isEqual:@"loaded"])
        event[@"draft"] = self.draftSnapshot;
    NSData *data = [NSJSONSerialization dataWithJSONObject:event options:0 error:nil];
    [NSNotificationCenter.defaultCenter postNotificationName:
        [@"GoddardComposerEvent." stringByAppendingString:self.token]
        object:[[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]];
}

- (BOOL)becomeFirstResponder {
    BOOL focused = [super becomeFirstResponder];
    if (focused) [self publish:@"focus"];
    return focused;
}

- (BOOL)resignFirstResponder {
    BOOL blurred = [super resignFirstResponder];
    if (blurred) [self publish:@"blur"];
    return blurred;
}

- (NSMutableDictionary *)expandedSelection {
    NSRange range = self.selectedRange;
    __block NSUInteger start = range.location, end = NSMaxRange(range);
    [self enumeratePastes:NSMakeRange(0, end) usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
        if (index < range.location) start += paste.payload.length - 1;
        end += paste.payload.length - 1;
    }];
    return [@{@"start": @(start), @"end": @(end)} mutableCopy];
}

- (void)selectionChanged:(NSNotification *)notification {
    if (self.updating || self.hasMarkedText) return;
    // AppKit can announce the caret before didChangeText. An edit already
    // reports its final selection, so only send standalone moves here.
    NSUInteger ticket = ++self.selectionTicket;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.token && ticket == self.selectionTicket && !self.hasMarkedText)
            [self publish:@"selection" details:self.expandedSelection];
    });
}

// A list edit may renumber several siblings. Keep attachments in their
// original order and make the entire replacement one undoable operation.
- (BOOL)applyListAction:(NSString *)action {
    NSRange selection = self.selectedRange;
    if (selection.length || ![self.bindings[@"cursor"] isEqual:@(selection.location)]) return NO;
    NSDictionary *edit = self.bindings[@"edits"][action];
    if (!edit) return NO;
    NSUInteger from = [edit[@"from"] unsignedIntegerValue];
    NSUInteger until = [edit[@"until"] unsignedIntegerValue];
    NSString *text = edit[@"text"];
    if (until < from || until > self.string.length || ![text isKindOfClass:NSString.class]) return NO;
    if (from == until && !text.length) return YES;
    NSRange range = NSMakeRange(from, until - from);
    NSMutableAttributedString *replacement = [[NSMutableAttributedString alloc]
        initWithString:text attributes:self.typingAttributes];
    NSMutableArray *chips = [NSMutableArray array];
    [self enumeratePastes:range usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
        [chips addObject:paste];
    }];
    NSUInteger chip = 0;
    for (NSUInteger i = 0; i < text.length; i++) {
        if ([text characterAtIndex:i] != NSAttachmentCharacter) continue;
        if (chip == chips.count) return NO;
        [replacement addAttribute:NSAttachmentAttributeName value:chips[chip++] range:NSMakeRange(i, 1)];
    }
    NSUInteger cursor = [edit[@"cursor"] unsignedIntegerValue];
    if (chip != chips.count || cursor > self.string.length - range.length + text.length) return NO;
    [self breakUndoCoalescing];
    [self restoreSelectionOnUndo:selection];
    self.updating = YES;
    [self insertText:replacement replacementRange:range];
    self.selectedRange = NSMakeRange(cursor, 0);
    self.updating = NO;
    [self breakUndoCoalescing];
    [self publishEdit];
    return YES;
}

- (GoddardPasteAttachment *)pasteAtIndex:(NSUInteger)index {
    if (index >= self.textStorage.length) return nil;
    id attachment = [self.textStorage attribute:NSAttachmentAttributeName atIndex:index effectiveRange:NULL];
    return [attachment isKindOfClass:GoddardPasteAttachment.class] ? attachment : nil;
}

- (void)openPaste:(GoddardPasteAttachment *)paste {
    NSMutableDictionary *details = self.expandedSelection;
    details[@"revision"] = paste.revision;
    [self publish:@"openPaste" details:details];
}

// Both click and hover require a hit inside the painted glyph. Layout
// returns the nearest glyph even in the whitespace after a line.
- (NSUInteger)pasteIndexAtPoint:(NSPoint)point bounds:(NSRect *)result {
    if (!self.token || self.hasMarkedText || !self.textStorage.length) return NSNotFound;
    NSPoint origin = self.textContainerOrigin;
    NSPoint local = NSMakePoint(point.x - origin.x, point.y - origin.y);
    NSLayoutManager *layout = self.layoutManager;
    NSUInteger glyph = [layout glyphIndexForPoint:local inTextContainer:self.textContainer];
    if (glyph >= layout.numberOfGlyphs) return NSNotFound;
    NSUInteger index = [layout characterIndexForGlyphAtIndex:glyph];
    if (![self pasteAtIndex:index]) return NSNotFound;
    NSRect bounds = [layout boundingRectForGlyphRange:NSMakeRange(glyph, 1) inTextContainer:self.textContainer];
    if (!NSPointInRect(local, bounds)) return NSNotFound;
    if (result) *result = NSOffsetRect(bounds, origin.x, origin.y);
    return index;
}

- (void)cancelHover:(NSNotification *)note {
    if (!self.hoverRevision) return;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(showPastePreview) object:nil];
    self.hoverRevision = nil;
    if (self.previewVisible) [self publish:@"hidePreview"];
    self.previewVisible = NO;
}

- (void)showPastePreview {
    NSUInteger index = [self pasteIndexAtPoint:self.hoverPoint bounds:NULL];
    if (!self.hoverRevision || ![[self pasteAtIndex:index].revision isEqual:self.hoverRevision]) {
        [self cancelHover:nil];
        return;
    }
    NSPoint point = [self convertPoint:self.hoverPoint toView:self.enclosingScrollView];
    self.previewVisible = YES;
    [self publish:@"preview" details:@{@"revision": self.hoverRevision, @"x": @(point.x), @"y": @(point.y)}];
}

- (void)hoverAtPoint:(NSPoint)point {
    NSUInteger index = [self pasteIndexAtPoint:point bounds:NULL];
    NSString *revision = [self pasteAtIndex:index].revision;
    self.hoverPoint = point;
    if ([revision isEqual:self.hoverRevision]) return;
    [self cancelHover:nil];
    if (!revision) return;
    self.hoverRevision = revision;
    [self performSelector:@selector(showPastePreview) withObject:nil afterDelay:0.5];
}

- (void)mouseMoved:(NSEvent *)event {
    [super mouseMoved:event];
    [self hoverAtPoint:[self convertPoint:event.locationInWindow fromView:nil]];
}

- (void)mouseExited:(NSEvent *)event {
    if (event.trackingArea == self.pasteTracking) [self cancelHover:nil];
    [super mouseExited:event];
}

- (BOOL)openPasteAtPoint:(NSPoint)point {
    return [self activatePasteAtPoint:point doubleClick:NO];
}

- (BOOL)activatePasteAtPoint:(NSPoint)point doubleClick:(BOOL)doubleClick {
    [self cancelHover:nil];
    NSRect bounds;
    NSUInteger index = [self pasteIndexAtPoint:point bounds:&bounds];
    if (index == NSNotFound) return NO;
    GoddardPasteAttachment *paste = [self pasteAtIndex:index];
    [self.window makeFirstResponder:self];
    if (doubleClick) {
        self.selectedRange = NSMakeRange(index, 1);
        if (self.canEditPaste) {
            [self editSelectedPaste:nil];
            return YES;
        }
    } else self.selectedRange = NSMakeRange(index + (point.x >= NSMidX(bounds)), 0);
    [self openPaste:paste];
    return YES;
}

- (void)mouseDown:(NSEvent *)event {
    [self cancelHover:nil];
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    if (event.clickCount == 2 && [self activatePasteAtPoint:point doubleClick:YES]) return;
    if (event.clickCount == 1 && !(event.modifierFlags & NSEventModifierFlagShift) &&
        [self openPasteAtPoint:point]) return;
    [super mouseDown:event];
}

- (void)openSelectedPaste:(id)sender {
    if (!self.token || self.hasMarkedText || self.selectedRange.length != 1) return;
    GoddardPasteAttachment *paste = [self pasteAtIndex:self.selectedRange.location];
    if (paste) [self openPaste:paste];
}

- (void)editSelectedPaste:(id)sender {
    if (!self.token || !self.canEditPaste || self.hasMarkedText || self.selectedRange.length != 1) return;
    GoddardPasteAttachment *paste = [self pasteAtIndex:self.selectedRange.location];
    if (!paste) return;
    NSRange glyphs = [self.layoutManager glyphRangeForCharacterRange:self.selectedRange actualCharacterRange:NULL];
    NSRect rect = [self.layoutManager boundingRectForGlyphRange:glyphs inTextContainer:self.textContainer];
    rect = NSOffsetRect(rect, self.textContainerOrigin.x, self.textContainerOrigin.y);
    rect = [self convertRect:rect toView:self.enclosingScrollView];
    NSMutableDictionary *details = self.expandedSelection;
    details[@"revision"] = paste.revision;
    details[@"left"] = @(NSMinX(rect));
    details[@"top"] = @(NSMinY(rect));
    details[@"bottom"] = @(NSMaxY(rect));
    [self publish:@"editPaste" details:details];
}

- (BOOL)showSelectedPasteMenu {
    NSRange selection = self.selectedRange;
    if (selection.length != 1 || ![self pasteAtIndex:selection.location]) return NO;
    NSMenu *menu = [NSMenu new];
    NSMenuItem *item = [menu addItemWithTitle:@"Open Pasted Text" action:@selector(openSelectedPaste:)
        keyEquivalent:@""];
    item.target = self;
    if (self.canEditPaste) {
        NSMenuItem *edit = [menu addItemWithTitle:@"Edit Pasted Text" action:@selector(editSelectedPaste:)
            keyEquivalent:@""];
        edit.target = self;
    }
    NSRange glyphs = [self.layoutManager glyphRangeForCharacterRange:selection actualCharacterRange:NULL];
    NSRect rect = [self.layoutManager boundingRectForGlyphRange:glyphs inTextContainer:self.textContainer];
    NSPoint origin = self.textContainerOrigin;
    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(origin.x + NSMinX(rect), origin.y + NSMaxY(rect))
        inView:self];
    return YES;
}

- (BOOL)forwardClipboardAction:(NSString *)action {
    if (!self.token || !self.editable || self.hasMarkedText) return NO;
    if (![action isEqual:@"paste"]) {
        __block BOOL hasChip = NO;
        [self enumeratePastes:self.selectedRange usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
            hasChip = YES;
        }];
        if (!hasChip) return NO;
    }
    [self publish:action details:self.expandedSelection];
    return YES;
}

- (void)copy:(id)sender {
    if (![self forwardClipboardAction:@"copy"]) [super copy:sender];
}

- (void)cut:(id)sender {
    if (![self forwardClipboardAction:@"cut"]) [super cut:sender];
}

- (void)paste:(id)sender {
    if (![self forwardClipboardAction:@"paste"]) [super paste:sender];
}

- (BOOL)performKeyEquivalent:(NSEvent *)event {
    NSEventModifierFlags flags = event.modifierFlags;
    BOOL redo = (flags & NSEventModifierFlagShift) != 0;
    if (self.token && self.editable && !self.hasMarkedText &&
        (flags & NSEventModifierFlagCommand) && !(flags & (NSEventModifierFlagControl | NSEventModifierFlagOption)) &&
        [event.charactersIgnoringModifiers.lowercaseString isEqual:@"z"] &&
        !(redo ? self.undoManager.canRedo : self.undoManager.canUndo)) {
        [self publish:redo ? @"redo" : @"undo" details:self.expandedSelection];
        return YES;
    }
    return [super performKeyEquivalent:event];
}

- (void)replaceRange:(NSRange)range withText:(NSAttributedString *)replacement selecting:(NSRange)inside {
    NSRange selection = self.selectedRange;
    [self breakUndoCoalescing];
    [self restoreSelectionOnUndo:selection];
    self.updating = YES;
    [self insertText:replacement replacementRange:range];
    self.selectedRange = inside;
    self.updating = NO;
    // Register last so the selection is restored after the text on redo.
    [self.undoManager registerUndoWithTarget:self handler:^(GoddardComposerTextView *view) {
        [view restoreSelectionOnUndo:inside];
    }];
    [self breakUndoCoalescing];
    [self publishEdit];
}

// Keep the selected attributed run intact, including paste attachments.
// Use the typed character so Option-produced delimiters work across layouts.
- (BOOL)wrapSelection:(NSString *)typed {
    NSRange selection = self.selectedRange;
    if (!selection.length || typed.length != 1 || self.selectedRanges.count != 1) return NO;
    for (NSString *pair in self.pairs) {
        if (pair.length != 2 || ![pair containsString:typed]) continue;
        NSMutableDictionary *attributes = self.typingAttributes.mutableCopy;
        [attributes removeObjectForKey:NSAttachmentAttributeName];
        NSMutableAttributedString *replacement = [[NSMutableAttributedString alloc]
            initWithString:pair attributes:attributes];
        [replacement insertAttributedString:[self.textStorage attributedSubstringFromRange:selection]
            atIndex:1];
        NSRange inside = NSMakeRange(selection.location + 1, selection.length);
        [self replaceRange:selection withText:replacement selecting:inside];
        return YES;
    }
    return NO;
}

- (void)keyDown:(NSEvent *)event {
    [self cancelHover:nil];
    if (!self.editable || self.hasMarkedText || !self.token) {
        [super keyDown:event];
        return;
    }
    NSEventModifierFlags flags = event.modifierFlags;
    BOOL command = (flags & NSEventModifierFlagCommand) != 0;
    BOOL shift = (flags & NSEventModifierFlagShift) != 0;
    BOOL option = (flags & NSEventModifierFlagOption) != 0;
    BOOL control = (flags & NSEventModifierFlagControl) != 0;
    if (!command && !control && [self wrapSelection:event.characters]) return;
    if (shift && !command && !option && !control && event.keyCode == 109 &&
        [self showSelectedPasteMenu]) return; // Shift-F10
    if (self.pickerVisible && !command && !control && !option && !shift) {
        NSString *key = @{@125: @"ArrowDown", @126: @"ArrowUp", @48: @"Tab", @53: @"Escape"}[@(event.keyCode)];
        if (key) {
            NSMutableDictionary *details = self.expandedSelection;
            details[@"key"] = key;
            details[@"repeat"] = @(event.isARepeat);
            [self publish:@"picker" details:details];
            return;
        }
    }
    if (event.keyCode == 36 || event.keyCode == 76) {
        if (shift || option || (control && !command)) {
            if (command || ![self applyListAction:@"newline"])
                [self insertText:@"\n" replacementRange:self.selectedRange];
        } else {
            NSMutableDictionary *details = self.expandedSelection;
            details[@"metaKey"] = @(command);
            details[@"repeat"] = @(event.isARepeat);
            [self publish:@"return" details:details];
        }
        return;
    }
    if (!command && !option && !control) {
        if (event.keyCode == 48 && [self applyListAction:shift ? @"outdent" : @"indent"]) return;
        if (event.keyCode == 51 && !shift && [self applyListAction:@"backspace"]) return;
    }
    [super keyDown:event];
}

- (void)didChangeText {
    [super didChangeText];
    if (!self.undoManager.undoing && !self.undoManager.redoing) [self publishEdit];
}

// AppKit can undo through textStorage without calling didChangeText. Wait
// for the complete group so the snapshot includes the restored selection.
- (void)historyChanged:(NSNotification *)notification {
    [self publishEdit];
}

- (void)publishEdit {
    [self cancelHover:nil];
    if (!self.updating && self.token && !self.hasMarkedText) {
        self.selectionTicket++;
        self.bindings = nil;
        self.version++;
        [self publish:@"changed"];
    }
}

- (void)receive:(NSNotification *)notification {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{ [self receive:notification]; });
        return;
    }
    if (!self.token || ![notification.object isKindOfClass:NSString.class]) return;
    NSData *data = [notification.object dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *command = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![command isKindOfClass:NSDictionary.class]) return;
    NSString *kind = command[@"kind"];
    if ([kind isEqual:@"detach"]) {
        [self cancelHover:nil];
        [self removeTrackingArea:self.pasteTracking];
        self.pasteTracking = nil;
        [NSNotificationCenter.defaultCenter removeObserver:self name:NSViewBoundsDidChangeNotification
            object:self.enclosingScrollView.contentView];
        [NSNotificationCenter.defaultCenter removeObserver:self name:NSWindowDidResignKeyNotification object:nil];
        [NSNotificationCenter.defaultCenter removeObserver:self
            name:[@"GoddardComposerCommand." stringByAppendingString:self.token] object:nil];
        [NSNotificationCenter.defaultCenter removeObserver:self name:nil object:self.undoManager];
        [NSNotificationCenter.defaultCenter removeObserver:self
            name:NSTextViewDidChangeSelectionNotification object:self];
        self.token = nil;
        self.enclosingScrollView.documentView = nil;
        return;
    }
    if ([kind isEqual:@"relabel"]) {
        [self cancelHover:nil];
        NSString *revision = command[@"revision"], *label = command[@"label"], *category = command[@"category"];
        if (!revision.length || !label.length || !category.length) return;
        // Target the attachment by identity. Replacing text storage would
        // invalidate undo and the current marked text or selection.
        [self enumeratePastes:NSMakeRange(0, self.string.length) usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
            if (![paste.revision isEqual:revision] || [paste.category isEqual:category]) return;
            GoddardPasteCell *cell = (GoddardPasteCell *)paste.attachmentCell;
            paste.category = category;
            cell.label = [[NSAttributedString alloc] initWithString:label attributes:@{
                NSFontAttributeName: cell.font, NSForegroundColorAttributeName: cell.accent,
            }];
            NSRange range = NSMakeRange(index, 1);
            [self.layoutManager invalidateLayoutForCharacterRange:range actualCharacterRange:NULL];
            [self.layoutManager invalidateDisplayForCharacterRange:range];
        }];
        return;
    }
    if ([kind isEqual:@"picker"]) {
        self.pickerVisible = [command[@"visible"] boolValue];
        return;
    }
    if ([kind isEqual:@"bindings"]) {
        if ([command[@"version"] isEqual:@(self.version)] && !self.hasMarkedText)
            self.bindings = [command[@"bindings"] isKindOfClass:NSDictionary.class] ? command[@"bindings"] : nil;
        return;
    }
    if (![command[@"version"] isEqual:@(self.version)] || self.hasMarkedText) {
        [self publish:self.hasMarkedText ? @"composing" : @"conflict"];
        return;
    }
    if ([kind isEqual:@"replacePaste"]) {
        if (!self.editable || !self.canEditPaste || self.selectedRanges.count != 1) return;
        NSString *text = command[@"text"], *revision = command[@"revision"];
        if (![text isKindOfClass:NSString.class] || !revision.length) return;
        // The caret may have moved while the paste editor was open.
        __block NSUInteger target = NSNotFound;
        [self enumeratePastes:NSMakeRange(0, self.string.length) usingBlock:^(GoddardPasteAttachment *paste, NSUInteger index) {
            if ([paste.revision isEqual:revision]) target = index;
        }];
        if (target == NSNotFound) return;
        NSAttributedString *replacement = [[NSAttributedString alloc] initWithString:@""];
        if (text.length) {
            NSString *next = command[@"nextRevision"], *label = command[@"label"];
            if (!next.length || [next isEqual:revision] || !label.length) return;
            replacement = [NSAttributedString attributedStringWithAttachment:
                [self attachment:text label:label revision:next]];
        }
        [self replaceRange:NSMakeRange(target, 1) withText:replacement
            selecting:NSMakeRange(target + replacement.length, 0)];
        [self.window makeFirstResponder:self];
        return;
    }
    if ([kind isEqual:@"finishCut"] || [kind isEqual:@"insertPaste"]) {
        // Clipboard writes cross the bridge. The text version alone does
        // not protect a selection moved while the write was in flight.
        if (!self.editable || self.selectedRanges.count != 1) return;
        NSDictionary *range = self.expandedSelection;
        if (![command[@"start"] isEqual:range[@"start"]] || ![command[@"end"] isEqual:range[@"end"]]) return;
        NSAttributedString *replacement;
        if ([kind isEqual:@"finishCut"]) {
            if (!self.selectedRange.length) return;
            replacement = [[NSAttributedString alloc] initWithString:@""];
        } else {
            if (![command[@"text"] isKindOfClass:NSString.class] || ![command[@"text"] length] ||
                ![command[@"pastes"] isKindOfClass:NSArray.class]) return;
            replacement = [self attributedText:command[@"text"] pastes:command[@"pastes"]];
            if (!replacement) return;
        }
        [self replaceRange:self.selectedRange withText:replacement
            selecting:NSMakeRange(self.selectedRange.location + replacement.length, 0)];
        return;
    }
    if ([kind isEqual:@"select"]) {
        NSUInteger start = [command[@"start"] unsignedIntegerValue];
        NSUInteger end = [command[@"end"] unsignedIntegerValue];
        if (start <= end) [self selectExpandedRange:NSMakeRange(start, end - start)];
        return;
    }
    if ([kind isEqual:@"focus"]) {
        [self.window makeFirstResponder:self];
        return;
    }
    if (![kind isEqual:@"load"]) return;
    [self cancelHover:nil];
    NSDictionary *draft = command[@"draft"];
    if (![draft isKindOfClass:NSDictionary.class] ||
        ![draft[@"text"] isKindOfClass:NSString.class] ||
        ![draft[@"pastes"] isKindOfClass:NSArray.class]) return;
    self.updating = YES;
    BOOL loaded = [self loadText:draft[@"text"] pastes:draft[@"pastes"]];
    if (loaded) {
        self.selectionTicket++;
        self.bindings = [command[@"bindings"] isKindOfClass:NSDictionary.class] ? command[@"bindings"] : nil;
        self.pairs = [command[@"pairs"] isKindOfClass:NSArray.class] ? command[@"pairs"] : nil;
        self.canEditPaste = [command[@"canEditPaste"] boolValue];
        self.editable = [command[@"editable"] boolValue];
        self.accessibilityLabel = command[@"label"];
        NSUInteger start = [draft[@"start"] unsignedIntegerValue];
        NSUInteger end = [draft[@"end"] unsignedIntegerValue];
        if (start <= end && end <= [draft[@"text"] length])
            [self selectExpandedRange:NSMakeRange(start, end - start)];
        self.version++;
    }
    self.updating = NO;
    [self publish:loaded ? @"loaded" : @"conflict"];
}
@end
