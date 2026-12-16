#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>

int goddard_trash_workspace(const char *path, char **message) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:YES relativeToURL:nil];
        NSError *error = nil;
        if ([[NSFileManager defaultManager] trashItemAtURL:url resultingItemURL:nil error:&error]) return 0;
        const char *description = error.localizedDescription.UTF8String;
        if (description != NULL) *message = strdup(description);
        return -1;
    }
}
