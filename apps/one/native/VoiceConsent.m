#import <AVFoundation/AVFoundation.h>
#import <Speech/Speech.h>

// Recognize only the attention cue. Neither audio buffers nor transcription
// cross the native boundary. Each notification carries the listening visit.
@interface GoddardVoiceConsent : NSObject
@end

@implementation GoddardVoiceConsent
static NSString *visit;
static AVAudioEngine *engine;
static SFSpeechRecognizer *recognizer;
static SFSpeechRecognitionTask *task;

+ (void)load {
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self selector:@selector(start:) name:@"GoddardConsentStart" object:nil];
    [center addObserver:self selector:@selector(stop:) name:@"GoddardConsentStop" object:nil];
}

+ (void)clear {
    visit = nil;
    [engine stop];
    [engine.inputNode removeTapOnBus:0];
    engine = nil;
    [task cancel];
    task = nil;
    recognizer = nil;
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

+ (void)listen:(NSString *)token {
    if (![visit isEqual:token] ||
        SFSpeechRecognizer.authorizationStatus != SFSpeechRecognizerAuthorizationStatusAuthorized) return;
    recognizer = [[SFSpeechRecognizer alloc] init];
    if (!recognizer.available || !recognizer.supportsOnDeviceRecognition) return;
    SFSpeechAudioBufferRecognitionRequest *request = [SFSpeechAudioBufferRecognitionRequest new];
    request.requiresOnDeviceRecognition = YES;
    request.shouldReportPartialResults = YES;
    request.contextualStrings = @[@"go ahead", @"go-ahead"];
    AVAudioEngine *capture = [AVAudioEngine new];
    AVAudioInputNode *input = capture.inputNode;
    AVAudioFormat *format = [input outputFormatForBus:0];
    if (!format.channelCount || !format.sampleRate) return;
    @try {
        [input installTapOnBus:0 bufferSize:1024 format:format
            block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
                [request appendAudioPCMBuffer:buffer];
            }];
        engine = capture;
        if (![engine startAndReturnError:NULL]) {
            [self clear];
            return;
        }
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
        if (!task) [self clear];
    } @catch (NSException *exception) {
        [self clear];
    }
}

+ (void)start:(NSNotification *)note {
    NSString *token = note.object;
    dispatch_async(dispatch_get_main_queue(), ^{
        [self clear];
        if (![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSSpeechRecognitionUsageDescription"] ||
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] != AVAuthorizationStatusAuthorized) return;
        visit = token;
        // Release the device even if the JS window is suspended.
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
