#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>
#import <CoreAudio/CoreAudio.h>
#import <Speech/Speech.h>
#import <os/lock.h>

// One tap serves both consumers. Only explicit consent recognition gets
// speech buffers. The playback gate only receives changes in room activity.
@interface GoddardVoiceConsent : NSObject
@end

@implementation GoddardVoiceConsent
static NSString *visit;
static NSString *ambient;
static NSString *device;
static AVAudioEngine *engine;
static SFSpeechRecognizer *recognizer;
static SFSpeechRecognitionTask *task;
static os_unfair_lock feedLock = OS_UNFAIR_LOCK_INIT;
static SFSpeechAudioBufferRecognitionRequest *feed;
static NSUInteger lease;
static BOOL busy;

+ (void)load {
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self selector:@selector(changeDevice:) name:@"GoddardVoiceDevice" object:nil];
    [center addObserver:self selector:@selector(reconfigure:) name:AVAudioEngineConfigurationChangeNotification object:nil];
    [center addObserver:self selector:@selector(start:) name:@"GoddardConsentStart" object:nil];
    [center addObserver:self selector:@selector(stop:) name:@"GoddardConsentStop" object:nil];
    [center addObserver:self selector:@selector(monitor:) name:@"GoddardAmbientStart" object:nil];
    [center addObserver:self selector:@selector(finish:) name:@"GoddardAmbientStop" object:nil];
}

+ (void)closeEngine {
    [engine stop];
    [engine.inputNode removeTapOnBus:0];
    engine = nil;
    busy = NO;
}

+ (void)clear {
    visit = nil;
    os_unfair_lock_lock(&feedLock);
    feed = nil;
    os_unfair_lock_unlock(&feedLock);
    [task cancel];
    task = nil;
    recognizer = nil;
    if (!ambient) [self closeEngine];
}

+ (void)stop:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([visit isEqual:note.object]) [self clear];
    });
}

+ (BOOL)heard:(NSString *)text {
    NSArray *words = [text.lowercaseString componentsSeparatedByCharactersInSet:
        NSCharacterSet.alphanumericCharacterSet.invertedSet];
    NSString *previous = nil;
    for (NSString *word in words) {
        if (!word.length) continue;
        if ([previous isEqual:@"go"] && [word isEqual:@"ahead"]) return YES;
        previous = word;
    }
    return NO;
}

// Same quarter-sampled RMS, 4800-frame tap and eight-buffer release as GPUI.
+ (unsigned)windows:(unsigned)remaining samples:(const float *)samples count:(unsigned)frames {
    if (!samples || !frames) return remaining;
    float energy = 0;
    for (unsigned i = 0; i < frames; i += 4) energy += samples[i] * samples[i];
    if (sqrtf(energy / ((frames + 3) / 4)) >= 0.012f) return 8;
    return remaining ? remaining - 1 : 0;
}

+ (BOOL)bindInput:(AVAudioInputNode *)input {
    if (!device.length) return YES;
    CFStringRef uid = (__bridge CFStringRef)device;
    AudioDeviceID target = kAudioObjectUnknown;
    AudioObjectPropertyAddress address = { kAudioHardwarePropertyTranslateUIDToDevice,
        kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
    UInt32 size = sizeof(target);
    OSStatus result = AudioObjectGetPropertyData(kAudioObjectSystemObject, &address,
        sizeof(uid), &uid, &size, &target);
    if (result || target == kAudioObjectUnknown || !input.audioUnit) return NO;
    return AudioUnitSetProperty(input.audioUnit, kAudioOutputUnitProperty_CurrentDevice,
        kAudioUnitScope_Global, 0, &target, size) == noErr;
}

+ (void)report {
    if (ambient) [NSNotificationCenter.defaultCenter
        postNotificationName:busy ? @"GoddardAmbientBusy" : @"GoddardAmbientQuiet" object:ambient];
}

+ (BOOL)capture {
    if (engine.running) return YES;
    [self closeEngine];
    @try {
        AVAudioEngine *capture = [AVAudioEngine new];
        AVAudioInputNode *input = capture.inputNode;
        if (![self bindInput:input]) return NO;
        AVAudioFormat *format = [input outputFormatForBus:0];
        if (!format.channelCount || !format.sampleRate) return NO;
        __block unsigned remaining = 0;
        __block unsigned pulses = 0;
        __weak AVAudioEngine *source = capture;
        [input installTapOnBus:0 bufferSize:4800 format:format
            block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
                if (os_unfair_lock_trylock(&feedLock)) {
                    [feed appendAudioPCMBuffer:buffer];
                    os_unfair_lock_unlock(&feedLock);
                }
                if (!buffer.floatChannelData) return;
                BOOL previous = remaining > 0;
                remaining = [self windows:remaining samples:buffer.floatChannelData[0] count:buffer.frameLength];
                BOOL active = remaining > 0;
                // Refresh a busy reading periodically. A dead input must not
                // leave the TypeScript queue waiting indefinitely.
                if (previous == active && (!active || ++pulses < 4)) return;
                pulses = 0;
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (!engine || engine != source) return;
                    busy = active;
                    [self report];
                });
            }];
        engine = capture;
        if ([engine startAndReturnError:NULL]) return YES;
    } @catch (NSException *exception) {}
    [self closeEngine];
    return NO;
}

+ (void)selectDevice:(NSString *)uid {
    if ([device isEqual:uid]) return;
    [self closeEngine];
    device = uid;
}

+ (void)changeDevice:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (![note.object isKindOfClass:NSString.class] || (!visit && !ambient)) return;
        [self selectDevice:note.object];
        if (task || ambient) {
            [self capture];
            [self report];
        }
    });
}

+ (void)reconfigure:(NSNotification *)note {
    // Configuration notifications also arrive from unrelated audio engines.
    // Ignore a retired tap if the user switched inputs while this was queued.
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!engine || engine != note.object) return;
        [self closeEngine];
        [self report];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 500 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            if (!engine && (task || ambient)) [self capture];
        });
    });
}

+ (void)finishMonitor {
    ambient = nil;
    lease++;
    if (!task) [self closeEngine];
}

+ (void)finish:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([ambient isEqual:note.object]) [self finishMonitor];
    });
}

+ (NSArray *)arguments:(NSNotification *)note {
    if (![note.object isKindOfClass:NSString.class]) return nil;
    NSData *data = [note.object dataUsingEncoding:NSUTF8StringEncoding];
    NSArray *args = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    if (![args isKindOfClass:NSArray.class] || args.count != 2 ||
        ![args[0] isKindOfClass:NSString.class] || ![args[1] isKindOfClass:NSString.class]) return nil;
    return args;
}

+ (void)monitor:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] != AVAuthorizationStatusAuthorized) return;
        NSArray *args = [self arguments:note];
        if (!args) return;
        BOOL changed = ![ambient isEqual:args[0]];
        ambient = args[0];
        [self selectDevice:args[1]];
        [self capture];
        if (changed) [self report];
        NSUInteger current = ++lease;
        // A suspended or abandoned JS runtime cannot keep the mic open.
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            if (current == lease) [self finishMonitor];
        });
    });
}

+ (void)listen:(NSString *)token {
    if (![visit isEqual:token] ||
        SFSpeechRecognizer.authorizationStatus != SFSpeechRecognizerAuthorizationStatusAuthorized) return;
    recognizer = [[SFSpeechRecognizer alloc] init];
    if (!recognizer.available || !recognizer.supportsOnDeviceRecognition || ![self capture]) return;
    SFSpeechAudioBufferRecognitionRequest *request = [SFSpeechAudioBufferRecognitionRequest new];
    request.requiresOnDeviceRecognition = YES;
    request.shouldReportPartialResults = YES;
    request.contextualStrings = @[@"go ahead", @"go-ahead"];
    task = [recognizer recognitionTaskWithRequest:request
        resultHandler:^(SFSpeechRecognitionResult *result, NSError *error) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (![visit isEqual:token]) return;
                BOOL heard = [self heard:result.bestTranscription.formattedString];
                if (!heard && !error && !result.final) return;
                [self clear];
                [NSNotificationCenter.defaultCenter
                    postNotificationName:heard ? @"GoddardConsentHeard" : @"GoddardConsentEnded"
                    object:token];
            });
        }];
    if (!task) { [self clear]; return; }
    os_unfair_lock_lock(&feedLock);
    feed = request;
    os_unfair_lock_unlock(&feedLock);
}

+ (void)start:(NSNotification *)note {
    dispatch_async(dispatch_get_main_queue(), ^{
        [self clear];
        if (![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSSpeechRecognitionUsageDescription"] ||
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] != AVAuthorizationStatusAuthorized) return;
        NSArray *args = [self arguments:note];
        if (!args) return;
        NSString *token = args[0];
        [self selectDevice:args[1]];
        visit = token;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            if ([visit isEqual:token]) [self clear];
        });
        if (SFSpeechRecognizer.authorizationStatus == SFSpeechRecognizerAuthorizationStatusNotDetermined) {
            [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus status) {
                dispatch_async(dispatch_get_main_queue(), ^{ [self listen:token]; });
            }];
        } else {
            [self listen:token];
        }
    });
}
@end
