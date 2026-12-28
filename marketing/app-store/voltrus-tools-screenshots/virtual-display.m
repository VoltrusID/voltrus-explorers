// A virtual Retina display for screenshots on a computer without one (CI
// runners have a 1x screen): it becomes the main display until this program
// ends. CGVirtualDisplay is private API: for our own screenshots only, never
// linked into the app.
// Build: clang -fobjc-arc -framework Foundation -framework CoreGraphics -o virtual-display virtual-display.m
// Usage: virtual-display <width> <height>   (points; pixels are twice that)
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

@interface CGVirtualDisplayDescriptor : NSObject
@property(strong) dispatch_queue_t queue;
@property(strong) NSString *name;
@property unsigned int maxPixelsWide, maxPixelsHigh, productID, vendorID, serialNum;
@property CGSize sizeInMillimeters;
@end
@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned int)width height:(unsigned int)height refreshRate:(double)rate;
@end
@interface CGVirtualDisplaySettings : NSObject
@property unsigned int hiDPI;
@property(strong) NSArray<CGVirtualDisplayMode *> *modes;
@end
@interface CGVirtualDisplay : NSObject
@property(readonly) CGDirectDisplayID displayID;
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@end

static int fail(const char *why) {
  fprintf(stderr, "virtual-display: %s\n", why);
  return 1;
}

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc != 3) return fail("usage: virtual-display <width> <height>");
    unsigned int width = atoi(argv[1]), height = atoi(argv[2]);
    CGVirtualDisplayDescriptor *descriptor = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
    if (!descriptor) return fail("this macOS has no CGVirtualDisplay");
    descriptor.queue = dispatch_get_main_queue();
    descriptor.name = @"Screenshots";
    descriptor.maxPixelsWide = width * 2;
    descriptor.maxPixelsHigh = height * 2;
    descriptor.sizeInMillimeters = CGSizeMake(width * 0.2, height * 0.2);
    descriptor.vendorID = 0x5654;
    descriptor.productID = 1;
    descriptor.serialNum = 1;
    CGVirtualDisplay *display =
        [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:descriptor];
    if (!display) return fail("could not create the display");
    Class Mode = NSClassFromString(@"CGVirtualDisplayMode");
    CGVirtualDisplaySettings *settings = [NSClassFromString(@"CGVirtualDisplaySettings") new];
    settings.hiDPI = 1;
    settings.modes = @[
      [[Mode alloc] initWithWidth:width * 2 height:height * 2 refreshRate:60],
      [[Mode alloc] initWithWidth:width height:height refreshRate:60],
    ];
    if (![display applySettings:settings]) return fail("could not set the display's modes");
    [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:2]];

    CGDirectDisplayID screen = display.displayID;
    NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(
        screen, (__bridge CFDictionaryRef)@{(__bridge id)kCGDisplayShowDuplicateLowResolutionModes : @YES}));
    CGDisplayModeRef retina = NULL;
    for (id entry in modes) {
      CGDisplayModeRef mode = (__bridge CGDisplayModeRef)entry;
      fprintf(stderr, "mode %zux%zu points, %zux%zu pixels\n", CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode),
              CGDisplayModeGetPixelWidth(mode), CGDisplayModeGetPixelHeight(mode));
      if (CGDisplayModeGetWidth(mode) == width && CGDisplayModeGetPixelWidth(mode) == width * 2) retina = mode;
    }
    if (!retina) return fail("no 2x mode");

    // Main display: at the origin, the others to its right.
    CGDirectDisplayID others[16];
    uint32_t count = 0;
    CGGetActiveDisplayList(16, others, &count);
    CGDisplayConfigRef config;
    CGBeginDisplayConfiguration(&config);
    CGConfigureDisplayWithDisplayMode(config, screen, retina, NULL);
    CGConfigureDisplayOrigin(config, screen, 0, 0);
    int32_t x = (int32_t)width;
    for (uint32_t i = 0; i < count; i++) {
      if (others[i] == screen) continue;
      CGConfigureDisplayOrigin(config, others[i], x, 0);
      x += (int32_t)CGDisplayPixelsWide(others[i]);
    }
    if (CGCompleteDisplayConfiguration(config, kCGConfigureForSession) != kCGErrorSuccess)
      return fail("could not make it the main display");
    [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:1]];
    if (CGMainDisplayID() != screen) return fail("it is not the main display");
    printf("ready\n");
    fflush(stdout);
    [NSRunLoop.mainRunLoop run];
  }
  return 0;
}
