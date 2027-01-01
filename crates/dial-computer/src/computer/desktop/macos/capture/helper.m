// Persistent capture-only worker: one JSON request line, then a JSON header and
// tightly packed premultiplied RGBA bytes for each requested image. AppKit owns
// the main run loop; no window is created and no temporary image file is used.
//
// A request with `intervalMs` is a screen-replay poll. It keeps one stream per
// display open between requests and answers {"kind":"unchanged"} when no display
// has drawn since the last reply, so a still screen costs neither a capture nor
// a pixel transfer.
//
// `dial-capture-helper audio` instead streams what the computer plays (system
// audio, never the microphone) as raw 16 kHz mono signed 16-bit little-endian
// PCM on stdout until stdout closes or the parent exits. Failures go to stderr
// with exit status 77 (permission) or 70 (anything else).
//
// `dial-capture-helper classify` reads raw 16 kHz mono s16le PCM on stdin
// through EOF and writes one JSON object with Apple's built-in on-device sound
// classifier results per one-second window (half overlapping):
// {"version":1,"windows":[{"start_ms":0,"end_ms":1000,"labels":[{"id":"door_bell","confidence":0.6}]}]}
// Failures go to stderr with exit status 65 (bad input) or 70.
#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <SoundAnalysis/SoundAnalysis.h>
#import <Vision/Vision.h>
#import <CoreVideo/CoreVideo.h>
#include <errno.h>
#include <math.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static BOOL WriteAll(const void *bytes, size_t count) {
	const uint8_t *cursor = bytes;
	while (count) {
		ssize_t written = write(STDOUT_FILENO, cursor, count);
		if (written < 0 && errno == EINTR) continue;
		if (written <= 0) return NO;
		cursor += written;
		count -= (size_t)written;
	}
	return YES;
}

static void Header(NSDictionary *value) {
	NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:NULL];
	if (!data || !WriteAll(data.bytes, data.length) || !WriteAll("\n", 1)) _exit(74);
}

static void Failure(NSString *code, NSString *message) {
	Header(@{ @"kind": @"error", @"code": code, @"error": message ?: @"Native capture failed" });
}

// Replay only. Keep the native dimensions for display geometry, but ask the
// compositor for the final size rather than a full Retina surface.
static CGSize ReplaySize(size_t width, size_t height, uint32_t maxEdge) {
	if (!maxEdge || MAX(width, height) <= maxEdge) return CGSizeMake(width, height);
	double ratio = (double)maxEdge / MAX(width, height);
	return CGSizeMake(MAX(1, round(width * ratio)), MAX(1, round(height * ratio)));
}

static const NSUInteger CAPTURE_RETRIES = 2;

static void CaptureNext(SCShareableContent *content, NSArray *requests, NSUInteger index,
	uint64_t maxPixels, NSUInteger retriesLeft, dispatch_block_t done) API_AVAILABLE(macos(14.0));

static void CaptureNext(SCShareableContent *content, NSArray *requests, NSUInteger index,
	uint64_t maxPixels, NSUInteger retriesLeft, dispatch_block_t done) {
	if (index == requests.count) { done(); return; }
	NSDictionary *request = requests[index];
	NSString *kind = request[@"kind"];
	uint32_t identifier = [request[@"id"] unsignedIntValue];
	SCContentFilter *filter = nil;
	CGRect bounds = CGRectZero;
	if ([kind isEqualToString:@"window"]) {
		for (SCWindow *window in content.windows) {
			if (window.windowID != identifier) continue;
			filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
			bounds = window.frame;
			break;
		}
	} else {
		for (SCDisplay *display in content.displays) {
			if (display.displayID != identifier) continue;
			filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
			bounds = display.frame;
			break;
		}
	}
	if (!filter) {
		Failure([kind isEqualToString:@"window"] ? @"WindowNotFound" : @"InvalidTarget", @"Capture target is no longer available");
		done(); return;
	}
	double width = ceil(filter.contentRect.size.width * filter.pointPixelScale);
	double height = ceil(filter.contentRect.size.height * filter.pointPixelScale);
	if (!isfinite(width) || !isfinite(height) || width < 1 || height < 1 ||
		width > UINT32_MAX || height > UINT32_MAX || width * height > maxPixels) {
		Failure(@"CaptureFailed", @"Native screenshot dimensions exceed the safety limit");
		done(); return;
	}
	SCStreamConfiguration *configuration = [SCStreamConfiguration new];
	configuration.width = (size_t)width;
	configuration.height = (size_t)height;
	configuration.pixelFormat = kCVPixelFormatType_32BGRA;
	configuration.colorSpaceName = kCGColorSpaceSRGB;
	configuration.showsCursor = NO;
	configuration.ignoreShadowsSingleWindow = YES;
	configuration.ignoreGlobalClipSingleWindow = YES;
	[SCScreenshotManager captureImageWithFilter:filter configuration:configuration completionHandler:^(CGImageRef image, NSError *error) {
		@autoreleasepool {
			if (error || !image) {
				BOOL denied = error.code == -3801 || error.code == -3803 || error.code == -3817;
				if (!denied && retriesLeft > 0) {
					// WindowServer/ScreenCaptureKit can fail transiently while a newly
					// opened or transitioning window finishes initializing its backing store.
					dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
						[SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:NO completionHandler:^(SCShareableContent *fresh, NSError *refreshError) {
							if (refreshError || !fresh) {
								Failure(refreshError.code == -3801 || refreshError.code == -3803 ? @"PermissionDenied" : @"CaptureFailed",
									error.localizedDescription ?: refreshError.localizedDescription ?: @"ScreenCaptureKit returned no image");
								done(); return;
							}
							CaptureNext(fresh, requests, index, maxPixels, retriesLeft - 1, done);
						}];
					});
					return;
				}
				Failure(denied ? @"PermissionDenied" : @"CaptureFailed",
					error.localizedDescription ?: @"ScreenCaptureKit returned no image");
				done(); return;
			}
			size_t pixelWidth = CGImageGetWidth(image), pixelHeight = CGImageGetHeight(image);
			if (!pixelWidth || !pixelHeight || pixelWidth > UINT32_MAX || pixelHeight > UINT32_MAX ||
				pixelWidth > maxPixels / pixelHeight || pixelWidth > SIZE_MAX / 4 / pixelHeight) {
				Failure(@"CaptureFailed", @"Native screenshot buffer exceeds the safety limit");
				done(); return;
			}
			size_t nativeWidth = pixelWidth, nativeHeight = pixelHeight;
			size_t stride = pixelWidth * 4, length = stride * pixelHeight;
			NSMutableData *pixels = [NSMutableData dataWithLength:length];
			CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
			CGContextRef bitmap = space ? CGBitmapContextCreate(pixels.mutableBytes, pixelWidth, pixelHeight, 8, stride,
				space, kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big) : NULL;
			if (space) CGColorSpaceRelease(space);
			if (!bitmap) {
				Failure(@"CaptureFailed", @"Could not create the screenshot pixel buffer");
				done(); return;
			}
			CGContextDrawImage(bitmap, CGRectMake(0, 0, pixelWidth, pixelHeight), image);
			CGContextRelease(bitmap);
			Header(@{ @"kind": @"frame", @"index": @(index), @"width": @(pixelWidth), @"height": @(pixelHeight),
				@"native": @[@(nativeWidth), @(nativeHeight)],
				@"byteLength": @(length), @"bounds": @{ @"x": @(bounds.origin.x), @"y": @(bounds.origin.y),
					@"width": @(bounds.size.width), @"height": @(bounds.size.height) } });
			if (!WriteAll(pixels.bytes, pixels.length)) _exit(74);
			CaptureNext(content, requests, index + 1, maxPixels, CAPTURE_RETRIES, done);
		}
	}];
}

static NSString *CaptureErrorCode(NSError *error) {
	// -3817: the user pressed Stop in the macOS recording menu. Report it like a
	// denial so replay waits for a restart instead of reopening the stream.
	return error.code == -3801 || error.code == -3803 || error.code == -3817 ? @"PermissionDenied" : @"CaptureFailed";
}

// One display's live replay stream. Every member is used on the main queue only.
API_AVAILABLE(macos(14.0))
@interface DialReplayStream : NSObject <SCStreamOutput, SCStreamDelegate>
@property(nonatomic) uint32_t display;
@property(nonatomic) uint32_t maxEdge;
@property(nonatomic) uint32_t intervalMs;
@property(nonatomic) CGRect layout;
@property(nonatomic) CGRect bounds;
@property(nonatomic) CGSize native;
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic, strong) id latest;
@property(nonatomic) BOOL fresh;
@property(nonatomic, strong) NSError *failure;
@end

@implementation DialReplayStream
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)buffer ofType:(SCStreamOutputType)type {
	if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(buffer)) return;
	NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(buffer, false);
	NSNumber *status = [attachments.firstObject objectForKey:SCStreamFrameInfoStatus];
	if (!status || (status.integerValue != SCFrameStatusComplete && status.integerValue != SCFrameStatusStarted)) return;
	CVImageBufferRef image = CMSampleBufferGetImageBuffer(buffer);
	if (!image) return;
	self.latest = (__bridge id)image;
	self.fresh = YES;
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
	dispatch_async(dispatch_get_main_queue(), ^{ self.failure = error; });
}
@end

static NSMutableDictionary<NSNumber *, DialReplayStream *> *ReplayStreams(void) API_AVAILABLE(macos(14.0)) {
	static NSMutableDictionary *streams;
	if (!streams) streams = [NSMutableDictionary dictionary];
	return streams;
}

static void CloseReplay(NSNumber *display) API_AVAILABLE(macos(14.0)) {
	DialReplayStream *replay = ReplayStreams()[display];
	if (!replay) return;
	[ReplayStreams() removeObjectForKey:display];
	if (!replay.failure) [replay.stream stopCaptureWithCompletionHandler:^(NSError *error) { (void)error; }];
}

static void ReplayFailure(NSString *code, NSString *message) API_AVAILABLE(macos(14.0)) {
	for (NSNumber *display in ReplayStreams().allKeys) CloseReplay(display);
	Failure(code, message);
}

// Open the stream for one display. Returns NO after reporting a failure.
static BOOL OpenReplay(SCShareableContent *content, NSDictionary *target, uint32_t intervalMs,
	uint64_t maxPixels) API_AVAILABLE(macos(14.0)) {
	uint32_t identifier = [target[@"id"] unsignedIntValue];
	SCDisplay *display = nil;
	for (SCDisplay *candidate in content.displays) {
		if (candidate.displayID == identifier) { display = candidate; break; }
	}
	if (!display) {
		ReplayFailure(@"InvalidTarget", @"Capture target is no longer available");
		return NO;
	}
	SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
	double width = ceil(filter.contentRect.size.width * filter.pointPixelScale);
	double height = ceil(filter.contentRect.size.height * filter.pointPixelScale);
	if (!isfinite(width) || !isfinite(height) || width < 1 || height < 1 ||
		width > UINT32_MAX || height > UINT32_MAX || width * height > maxPixels) {
		ReplayFailure(@"CaptureFailed", @"Native screenshot dimensions exceed the safety limit");
		return NO;
	}
	DialReplayStream *replay = [DialReplayStream new];
	replay.display = identifier;
	replay.maxEdge = [target[@"maxEdge"] unsignedIntValue];
	replay.intervalMs = intervalMs;
	replay.layout = CGDisplayBounds(identifier);
	replay.bounds = display.frame;
	replay.native = CGSizeMake(width, height);
	CGSize output = ReplaySize((size_t)width, (size_t)height, replay.maxEdge);
	SCStreamConfiguration *configuration = [SCStreamConfiguration new];
	configuration.width = (size_t)output.width;
	configuration.height = (size_t)output.height;
	configuration.pixelFormat = kCVPixelFormatType_32BGRA;
	configuration.colorSpaceName = kCGColorSpaceSRGB;
	configuration.showsCursor = NO;
	configuration.minimumFrameInterval = CMTimeMake(intervalMs, 1000);
	replay.stream = [[SCStream alloc] initWithFilter:filter configuration:configuration delegate:replay];
	NSError *error = nil;
	if (![replay.stream addStreamOutput:replay type:SCStreamOutputTypeScreen
			sampleHandlerQueue:dispatch_get_main_queue() error:&error]) {
		ReplayFailure(CaptureErrorCode(error), error.localizedDescription);
		return NO;
	}
	ReplayStreams()[@(identifier)] = replay;
	[replay.stream startCaptureWithCompletionHandler:^(NSError *startError) {
		if (startError) dispatch_async(dispatch_get_main_queue(), ^{ replay.failure = startError; });
	}];
	return YES;
}

static void SendReplay(DialReplayStream *replay, NSUInteger index) API_AVAILABLE(macos(14.0)) {
	CVPixelBufferRef image = (__bridge CVPixelBufferRef)replay.latest;
	if (CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) _exit(74);
	size_t width = CVPixelBufferGetWidth(image), height = CVPixelBufferGetHeight(image);
	size_t source = CVPixelBufferGetBytesPerRow(image), stride = width * 4;
	const uint8_t *base = CVPixelBufferGetBaseAddress(image);
	NSMutableData *pixels = [NSMutableData dataWithLength:stride * height];
	uint8_t *out = pixels.mutableBytes;
	for (size_t y = 0; y < height; y++) {
		const uint8_t *from = base + y * source;
		uint8_t *to = out + y * stride;
		for (size_t x = 0; x < stride; x += 4) {
			to[x] = from[x + 2];
			to[x + 1] = from[x + 1];
			to[x + 2] = from[x];
			to[x + 3] = from[x + 3];
		}
	}
	CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
	replay.fresh = NO;
	CGRect bounds = replay.bounds;
	Header(@{ @"kind": @"frame", @"index": @(index), @"width": @(width), @"height": @(height),
		@"native": @[@((size_t)replay.native.width), @((size_t)replay.native.height)],
		@"byteLength": @(pixels.length), @"bounds": @{ @"x": @(bounds.origin.x), @"y": @(bounds.origin.y),
			@"width": @(bounds.size.width), @"height": @(bounds.size.height) } });
	if (!WriteAll(pixels.bytes, pixels.length)) _exit(74);
}

// Answer once every stream has drawn; only a newly opened stream makes this wait.
static void AnswerReplay(NSArray *targets, CFAbsoluteTime deadline, dispatch_block_t done) API_AVAILABLE(macos(14.0)) {
	BOOL ready = YES, fresh = NO;
	for (NSDictionary *target in targets) {
		DialReplayStream *replay = ReplayStreams()[target[@"id"]];
		if (replay.failure) {
			ReplayFailure(CaptureErrorCode(replay.failure), replay.failure.localizedDescription);
			done(); return;
		}
		ready = ready && replay.latest;
		fresh = fresh || replay.fresh;
	}
	if (!ready) {
		if (CFAbsoluteTimeGetCurrent() >= deadline) {
			ReplayFailure(@"CaptureFailed", @"The replay stream delivered no frame");
			done(); return;
		}
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
			AnswerReplay(targets, deadline, done);
		});
		return;
	}
	if (!fresh) { Header(@{ @"kind": @"unchanged" }); done(); return; }
	// Several displays form one picture, so a change on one resends them all.
	NSUInteger index = 0;
	for (NSDictionary *target in targets) SendReplay(ReplayStreams()[target[@"id"]], index++);
	done();
}

static void Replay(NSArray *targets, uint32_t intervalMs, uint64_t maxPixels, dispatch_block_t done) API_AVAILABLE(macos(14.0)) {
	NSMutableSet *wanted = [NSMutableSet set];
	NSMutableArray *missing = [NSMutableArray array];
	for (NSDictionary *target in targets) {
		NSNumber *identifier = target[@"id"];
		[wanted addObject:identifier];
		DialReplayStream *replay = ReplayStreams()[identifier];
		if (replay && !replay.failure && (replay.maxEdge != [target[@"maxEdge"] unsignedIntValue] ||
				replay.intervalMs != intervalMs || !CGRectEqualToRect(replay.layout, CGDisplayBounds(replay.display)))) {
			CloseReplay(identifier);
			replay = nil;
		}
		if (!replay) [missing addObject:target];
	}
	for (NSNumber *display in ReplayStreams().allKeys) {
		if (![wanted containsObject:display]) CloseReplay(display);
	}
	CFAbsoluteTime deadline = CFAbsoluteTimeGetCurrent() + 3;
	if (!missing.count) { AnswerReplay(targets, deadline, done); return; }
	[SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
		dispatch_async(dispatch_get_main_queue(), ^{
			if (error || !content) {
				ReplayFailure(CaptureErrorCode(error), error.localizedDescription ?: @"ScreenCaptureKit returned no shareable content");
				done(); return;
			}
			for (NSDictionary *target in missing) {
				if (!OpenReplay(content, target, intervalMs, maxPixels)) { done(); return; }
			}
			AnswerReplay(targets, deadline, done);
		});
	}];
}

static void Request(NSDictionary *request, dispatch_block_t done) {
	NSArray *targets = request[@"requests"];
	NSNumber *limit = request[@"maxPixels"];
	id interval = request[@"intervalMs"];
	BOOL valid = [targets isKindOfClass:NSArray.class] && targets.count > 0 && targets.count <= 64 &&
		[limit isKindOfClass:NSNumber.class] && limit.unsignedLongLongValue > 0 && limit.unsignedLongLongValue <= 268435456 &&
		(!interval || ([interval isKindOfClass:NSNumber.class] && [interval doubleValue] >= 1 && [interval doubleValue] <= 60000));
	for (id target in valid ? targets : @[]) {
		if (![target isKindOfClass:NSDictionary.class]) { valid = NO; break; }
		id kind = target[@"kind"], identifier = target[@"id"];
		double number = [identifier isKindOfClass:NSNumber.class] ? [identifier doubleValue] : 0;
		if ((![@"window" isEqual:kind] && ![@"display" isEqual:kind]) || number < 1 || number > UINT32_MAX || floor(number) != number) {
			valid = NO; break;
		}
		id edge = target[@"maxEdge"];
		if ((interval && ![@"display" isEqual:kind]) ||
			(edge && (!interval || ![edge isKindOfClass:NSNumber.class] || targets.count != 1 ||
			[edge doubleValue] < 1 || [edge doubleValue] != [edge unsignedIntValue]))) {
			valid = NO; break;
		}
	}
	if (!valid) { Failure(@"InvalidTarget", @"Malformed native capture request"); done(); return; }
	if (interval) {
		// The open stream reports a revoked permission itself; no check per poll.
		if (@available(macOS 14.0, *)) {
			Replay(targets, [interval unsignedIntValue], limit.unsignedLongLongValue, done);
		} else {
			Failure(@"Unsupported", @"Screen replay streaming requires macOS 14 or later"); done();
		}
		return;
	}
	if (!CGPreflightScreenCaptureAccess()) {
		Failure(@"PermissionDenied", @"Screen Recording permission is not granted"); done(); return;
	}
	if (@available(macOS 14.0, *)) {
		[SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:NO completionHandler:^(SCShareableContent *content, NSError *error) {
			if (error || !content) {
				Failure(error.code == -3801 || error.code == -3803 ? @"PermissionDenied" : @"CaptureFailed",
					error.localizedDescription ?: @"ScreenCaptureKit returned no shareable content");
				done(); return;
			}
			CaptureNext(content, targets, 0, limit.unsignedLongLongValue, CAPTURE_RETRIES, done);
		}];
	} else {
		Failure(@"Unsupported", @"ScreenCaptureKit capture worker requires macOS 14 or later"); done();
	}
}

API_AVAILABLE(macos(13.0))
@interface DialAudioOutput : NSObject <SCStreamOutput, SCStreamDelegate>
@end

static void AudioFailure(NSString *message, int status) {
	fprintf(stderr, "%s\n", (message ?: @"System audio capture failed").UTF8String);
	_exit(status);
}

@implementation DialAudioOutput
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)buffer ofType:(SCStreamOutputType)type {
	if (type != SCStreamOutputTypeAudio || !CMSampleBufferIsValid(buffer)) return;
	const AudioStreamBasicDescription *format =
		CMAudioFormatDescriptionGetStreamBasicDescription(CMSampleBufferGetFormatDescription(buffer));
	if (!format || format->mFormatID != kAudioFormatLinearPCM || !(format->mFormatFlags & kAudioFormatFlagIsFloat) ||
		format->mBitsPerChannel != 32 || format->mChannelsPerFrame == 0) return;
	size_t listSize = 0;
	if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(buffer, &listSize, NULL, 0, NULL, NULL, 0, NULL) != noErr || !listSize) return;
	AudioBufferList *list = malloc(listSize);
	if (!list) return;
	CMBlockBufferRef block = NULL;
	if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(buffer, NULL, list, listSize, NULL, NULL,
			kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment, &block) == noErr) {
		CMItemCount frames = CMSampleBufferGetNumSamples(buffer);
		BOOL interleaved = !(format->mFormatFlags & kAudioFormatFlagIsNonInterleaved);
		UInt32 channels = interleaved ? format->mChannelsPerFrame : list->mNumberBuffers;
		BOOL sized = frames > 0 && frames <= 1 << 20 && channels > 0;
		for (UInt32 b = 0; sized && b < list->mNumberBuffers; b++) {
			size_t need = (size_t)frames * sizeof(float) * (interleaved ? channels : 1);
			if (!list->mBuffers[b].mData || list->mBuffers[b].mDataByteSize < need) sized = NO;
		}
		int16_t *out = sized ? malloc((size_t)frames * sizeof(int16_t)) : NULL;
		if (out) {
			for (CMItemCount i = 0; i < frames; i++) {
				float sum = 0;
				for (UInt32 c = 0; c < channels; c++) {
					sum += interleaved ? ((const float *)list->mBuffers[0].mData)[i * channels + c]
						: ((const float *)list->mBuffers[c].mData)[i];
				}
				float value = sum / (float)channels;
				if (!isfinite(value)) value = 0;
				value = fmaxf(-1.0f, fminf(1.0f, value));
				out[i] = (int16_t)(value < 0 ? value * 32768.0f : value * 32767.0f);
			}
			BOOL written = WriteAll(out, (size_t)frames * sizeof(int16_t));
			free(out);
			if (!written) _exit(0);
		}
	}
	if (block) CFRelease(block);
	free(list);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
	AudioFailure(error.localizedDescription, error.code == -3801 || error.code == -3803 ? 77 : 70);
}
@end

static void StartAudio(void) API_AVAILABLE(macos(14.0)) {
	if (!CGPreflightScreenCaptureAccess()) AudioFailure(@"Screen Recording permission is not granted", 77);
	[SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
		if (error || content.displays.count == 0) {
			AudioFailure(error.localizedDescription ?: @"No display to capture audio with",
				error.code == -3801 || error.code == -3803 ? 77 : 70);
		}
		SCDisplay *display = content.displays.firstObject;
		for (SCDisplay *candidate in content.displays) {
			if (candidate.displayID == CGMainDisplayID()) { display = candidate; break; }
		}
		SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
		SCStreamConfiguration *configuration = [SCStreamConfiguration new];
		configuration.capturesAudio = YES;
		configuration.excludesCurrentProcessAudio = YES;
		configuration.sampleRate = 16000;
		configuration.channelCount = 1;
		// Audio rides on a display stream; keep its video as small and rare as allowed.
		configuration.width = 2;
		configuration.height = 2;
		configuration.minimumFrameInterval = CMTimeMake(1, 1);
		configuration.showsCursor = NO;
		static DialAudioOutput *output;
		static SCStream *stream;
		output = [DialAudioOutput new];
		stream = [[SCStream alloc] initWithFilter:filter configuration:configuration delegate:output];
		NSError *addError = nil;
		dispatch_queue_t queue = dispatch_queue_create("dial.replay.audio", DISPATCH_QUEUE_SERIAL);
		if (![stream addStreamOutput:output type:SCStreamOutputTypeAudio sampleHandlerQueue:queue error:&addError]) {
			AudioFailure(addError.localizedDescription, 70);
		}
		[stream startCaptureWithCompletionHandler:^(NSError *startError) {
			if (startError) {
				AudioFailure(startError.localizedDescription,
					startError.code == -3801 || startError.code == -3803 ? 77 : 70);
			}
		}];
	}];
}

static const double kClassifyRate = 16000;
/// Longest clip classified: the longest replay history plus padding.
static const size_t kClassifyMaxSamples = 16000 * 620;

@interface DialSoundObserver : NSObject <SNResultsObserving>
@property(nonatomic, strong) NSMutableArray *windows;
@property(nonatomic, strong) NSString *failure;
@property(nonatomic, strong) dispatch_semaphore_t done;
@end

@implementation DialSoundObserver
- (void)request:(id<SNRequest>)request didProduceResult:(id<SNResult>)result {
	if (![result isKindOfClass:SNClassificationResult.class]) return;
	SNClassificationResult *classified = (SNClassificationResult *)result;
	NSMutableArray *labels = [NSMutableArray array];
	for (SNClassification *item in classified.classifications) {
		if (labels.count == 5) break;
		if (item.confidence < 0.05) continue;
		[labels addObject:@{ @"id": item.identifier, @"confidence": @(round(item.confidence * 1000) / 1000) }];
	}
	CMTimeRange range = classified.timeRange;
	double start = CMTimeGetSeconds(range.start), length = CMTimeGetSeconds(range.duration);
	if (!isfinite(start) || !isfinite(length) || length <= 0) return;
	[self.windows addObject:@{ @"start_ms": @((uint64_t)llround(fmax(0, start) * 1000)),
		@"end_ms": @((uint64_t)llround(fmax(0, start + length) * 1000)), @"labels": labels }];
}
- (void)request:(id<SNRequest>)request didFailWithError:(NSError *)error {
	self.failure = error.localizedDescription ?: @"Sound classification failed";
	dispatch_semaphore_signal(self.done);
}
- (void)requestDidComplete:(id<SNRequest>)request {
	dispatch_semaphore_signal(self.done);
}
@end

static int Classify(void) {
	NSMutableData *pcm = [NSMutableData data];
	uint8_t chunk[65536];
	ssize_t got;
	while ((got = read(STDIN_FILENO, chunk, sizeof chunk)) != 0) {
		if (got < 0) {
			if (errno == EINTR) continue;
			fprintf(stderr, "could not read audio\n");
			return 70;
		}
		[pcm appendBytes:chunk length:(NSUInteger)got];
		if (pcm.length > kClassifyMaxSamples * 2) { fprintf(stderr, "audio exceeds the classifier limit\n"); return 65; }
	}
	AVAudioFrameCount frames = (AVAudioFrameCount)(pcm.length / 2);
	if (frames == 0) { fprintf(stderr, "no audio on stdin\n"); return 65; }
	AVAudioFormat *format = [[AVAudioFormat alloc] initWithCommonFormat:AVAudioPCMFormatFloat32
		sampleRate:kClassifyRate channels:1 interleaved:NO];
	NSError *error = nil;
	SNClassifySoundRequest *request = [[SNClassifySoundRequest alloc]
		initWithClassifierIdentifier:SNClassifierIdentifierVersion1 error:&error];
	if (!request) { fprintf(stderr, "%s\n", (error.localizedDescription ?: @"no sound classifier").UTF8String); return 70; }
	request.windowDuration = CMTimeMakeWithSeconds(1.0, 1000);
	request.overlapFactor = 0.5;
	SNAudioStreamAnalyzer *analyzer = [[SNAudioStreamAnalyzer alloc] initWithFormat:format];
	DialSoundObserver *observer = [DialSoundObserver new];
	observer.windows = [NSMutableArray array];
	observer.done = dispatch_semaphore_create(0);
	if (![analyzer addRequest:request withObserver:observer error:&error]) {
		fprintf(stderr, "%s\n", (error.localizedDescription ?: @"could not start the sound classifier").UTF8String);
		return 70;
	}
	const int16_t *samples = pcm.bytes;
	const AVAudioFrameCount block = 8192;
	for (AVAudioFrameCount at = 0; at < frames; at += block) {
		@autoreleasepool {
			AVAudioFrameCount count = MIN(block, frames - at);
			AVAudioPCMBuffer *buffer = [[AVAudioPCMBuffer alloc] initWithPCMFormat:format frameCapacity:count];
			buffer.frameLength = count;
			float *out = buffer.floatChannelData[0];
			for (AVAudioFrameCount i = 0; i < count; i++) out[i] = samples[at + i] / 32768.0f;
			[analyzer analyzeAudioBuffer:buffer atAudioFramePosition:at];
		}
	}
	[analyzer completeAnalysis];
	if (dispatch_semaphore_wait(observer.done, dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_SEC))) {
		fprintf(stderr, "sound classification timed out\n");
		return 70;
	}
	if (observer.failure) { fprintf(stderr, "%s\n", observer.failure.UTF8String); return 70; }
	NSData *json = [NSJSONSerialization dataWithJSONObject:@{ @"version": @1, @"windows": observer.windows }
		options:0 error:NULL];
	if (!json || !WriteAll(json.bytes, json.length) || !WriteAll("\n", 1)) return 74;
	return 0;
}

// `dial-capture-helper ocr` reads PNG bytes on stdin through EOF and runs
// Apple's on-device Vision text recognizer, outputting normalized top-left
// bounding boxes as JSON:
// {"engine":"apple-vision","lines":[{"text":"...","x":0.1,"y":0.2,"width":0.3,"height":0.05,"confidence":0.98}]}
static const size_t kOcrMaxBytes = 64 * 1024 * 1024;

static int Ocr(void) {
	NSMutableData *png = [NSMutableData data];
	uint8_t buf[65536];
	for (;;) {
		ssize_t n = read(STDIN_FILENO, buf, sizeof(buf));
		if (n < 0 && errno == EINTR) continue;
		if (n < 0) { fprintf(stderr, "could not read image: %s\n", strerror(errno)); return 65; }
		if (n == 0) break;
		[png appendBytes:buf length:(NSUInteger)n];
		if (png.length > kOcrMaxBytes) { fprintf(stderr, "image exceeds OCR limit\n"); return 65; }
	}
	if (png.length == 0) { fprintf(stderr, "no image on stdin\n"); return 65; }
	VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] initWithCompletionHandler:nil];
	request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
	request.usesLanguageCorrection = YES;
	VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithData:png options:@{}];
	NSError *error = nil;
	if (![handler performRequests:@[request] error:&error]) {
		fprintf(stderr, "%s\n", (error.localizedDescription ?: @"Vision OCR failed").UTF8String);
		return 70;
	}
	NSMutableArray *lines = [NSMutableArray array];
	for (VNRecognizedTextObservation *obs in request.results) {
		VNRecognizedText *top = [[obs topCandidates:1] firstObject];
		if (!top || top.string.length == 0) continue;
		CGRect box = obs.boundingBox;
		// Vision uses bottom-left normalized coordinates; convert to top-left.
		double topY = 1.0 - box.origin.y - box.size.height;
		[lines addObject:@{
			@"text": top.string,
			@"x": @(box.origin.x),
			@"y": @(topY),
			@"width": @(box.size.width),
			@"height": @(box.size.height),
			@"confidence": @(top.confidence),
		}];
	}
	NSData *json = [NSJSONSerialization dataWithJSONObject:@{ @"engine": @"apple-vision", @"lines": lines }
		options:0 error:NULL];
	if (!json || !WriteAll(json.bytes, json.length) || !WriteAll("\n", 1)) return 74;
	return 0;
}

int main(int argc, char **argv) {
	@autoreleasepool {
		signal(SIGPIPE, SIG_IGN);
		// Classification and OCR need no window server, capture permission or run loop.
		if (argc > 1 && strcmp(argv[1], "classify") == 0) return Classify();
		if (argc > 1 && strcmp(argv[1], "ocr") == 0) return Ocr();
		[NSApplication sharedApplication];
		[NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
		(void)CGMainDisplayID();
		pid_t parent = getppid();
		__attribute__((objc_precise_lifetime)) dispatch_source_t death = dispatch_source_create(DISPATCH_SOURCE_TYPE_PROC, (uintptr_t)parent,
			DISPATCH_PROC_EXIT, dispatch_get_main_queue());
		if (death) { dispatch_source_set_event_handler(death, ^{ _exit(0); }); dispatch_resume(death); }
		if (argc > 1 && strcmp(argv[1], "audio") == 0) {
			if (@available(macOS 14.0, *)) {
				dispatch_async(dispatch_get_main_queue(), ^{ StartAudio(); });
				[NSApp run];
			}
			AudioFailure(@"System audio capture requires macOS 14 or later", 70);
		}
		dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
			char *line = NULL;
			size_t capacity = 0;
			ssize_t length;
			while ((length = getline(&line, &capacity, stdin)) > 0) {
				@autoreleasepool {
					if (length > 65536) { Failure(@"InvalidTarget", @"Native capture request is too large"); break; }
					NSData *data = [NSData dataWithBytes:line length:(NSUInteger)length];
					id request = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
					if (![request isKindOfClass:NSDictionary.class]) { Failure(@"InvalidTarget", @"Invalid capture request JSON"); continue; }
					dispatch_semaphore_t completed = dispatch_semaphore_create(0);
					dispatch_async(dispatch_get_main_queue(), ^{ Request(request, ^{ dispatch_semaphore_signal(completed); }); });
					dispatch_semaphore_wait(completed, DISPATCH_TIME_FOREVER);
				}
			}
			free(line);
			_exit(0);
		});
		[NSApp run];
		return 0;
	}
}
