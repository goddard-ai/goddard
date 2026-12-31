#import <AppKit/AppKit.h>

// TextKit uses a single attachment character per paste. At the One boundary
// all strings, ranges and selections refer to the expanded UTF-16 draft.
@interface GoddardComposerTextView : NSTextView
// Supplied by the host before loading the draft. No asset I/O during layout.
@property(strong) NSImage *fileIcon;
@property(strong) NSColor *chipAccent;
// Mount a new draft with its labeled ranges. Clears the previous undo stack.
- (BOOL)loadText:(NSString *)text pastes:(NSArray<NSDictionary *> *)pastes;
- (BOOL)insertPaste:(NSString *)text label:(NSString *)label revision:(NSString *)revision;
- (NSDictionary *)draftSnapshot;
- (void)selectExpandedRange:(NSRange)selection;
@end
