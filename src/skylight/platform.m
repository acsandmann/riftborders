// Native framework queries. Objects returned by Copy/Create are owned by the caller.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

extern AXError _AXUIElementGetWindow(AXUIElementRef, CGWindowID *);
extern NSString *const SLSWindowQueryKeyOwner, *const SLSWindowQueryKeySpaces;
extern NSString *const SLSWindowQueryKeyWorkspaceWindowListOptions;
extern CFTypeRef SLSWindowQueryCreate(CFDictionaryRef);
extern CFTypeRef SLSWindowQueryRun(int, CFTypeRef, int);
extern CFTypeRef SLSWindowQueryResultCopyWindows(CFTypeRef);

// These entry points are optional on older macOS releases.
extern uint32_t SLSDisplayChangedSeed(void) __attribute__((weak_import));
extern int SLSMoveWindowOnMatchingDisplayChangedSeed(int, uint32_t, const CGPoint *, uint32_t)
    __attribute__((weak_import));
extern CFArrayRef SLSWindowIteratorGetResolvedCornerRadii(CFTypeRef, intptr_t)
    __attribute__((weak_import));

bool rb_move_overlay(int connection, uint32_t window, CGPoint point) {
    if (!SLSDisplayChangedSeed || !SLSMoveWindowOnMatchingDisplayChangedSeed) return false;
    if (point.x != trunc(point.x) || point.y != trunc(point.y) ||
        point.x < INT32_MIN || point.x > INT32_MAX || point.y < INT32_MIN || point.y > INT32_MAX) return false;
    uint32_t seed = SLSDisplayChangedSeed();
    return seed && !SLSMoveWindowOnMatchingDisplayChangedSeed(connection, window, &point, seed)
        && seed == SLSDisplayChangedSeed();
}

double rb_corner_radius(CFTypeRef iterator, intptr_t index) {
    if (!SLSWindowIteratorGetResolvedCornerRadii) return -1;
    NSArray *values = CFBridgingRelease(SLSWindowIteratorGetResolvedCornerRadii(iterator, index));
    if (values.count != 1 && values.count != 4) return -1;
    double previous = -1;
    for (id value in values) {
        if (CFGetTypeID((__bridge CFTypeRef)value) != CFNumberGetTypeID()) return -1;
        double radius = [value doubleValue];
        if (!(radius >= 0 && radius <= 500) || (previous >= 0 && fabs(previous - radius) > .01)) return -1;
        previous = radius;
    }
    return previous;
}

uint32_t rb_ax_focused_window(pid_t pid) {
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    if (!app) return 0;
    CFTypeRef window = NULL;
    CGWindowID id = 0;
    if (!AXUIElementSetMessagingTimeout(app, .025f) &&
        !AXUIElementCopyAttributeValue(app, kAXFocusedWindowAttribute, &window) && window) {
        if (_AXUIElementGetWindow(window, &id)) id = 0;
        CFRelease(window);
    }
    CFRelease(app);
    return id;
}

CFTypeRef rb_copy_app_windows(int connection, int owner, const uint64_t *ids, size_t count) {
    NSMutableArray *spaces = [NSMutableArray arrayWithCapacity:count];
    for (size_t i = 0; i < count; ++i) [spaces addObject:@(ids[i])];
    NSDictionary *options = @{SLSWindowQueryKeyOwner: @(owner), SLSWindowQueryKeySpaces: spaces,
                              SLSWindowQueryKeyWorkspaceWindowListOptions: @2};
    CFTypeRef query = SLSWindowQueryCreate((__bridge CFDictionaryRef)options);
    if (!query) return NULL;
    CFTypeRef result = SLSWindowQueryRun(connection, query, 2);
    CFRelease(query);
    if (!result) return NULL;
    CFTypeRef iterator = SLSWindowQueryResultCopyWindows(result);
    CFRelease(result);
    return iterator;
}

static uint8_t channel(CGFloat value) { return (uint8_t)round(fmax(0, fmin(value, 1)) * 255); }

uint32_t rb_system_colors(bool *dark) {
    CFPreferencesSynchronize(kCFPreferencesAnyApplication, kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
    id theme = CFBridgingRelease(CFPreferencesCopyValue(CFSTR("AppleInterfaceStyle"),
        kCFPreferencesAnyApplication, kCFPreferencesCurrentUser, kCFPreferencesAnyHost));
    *dark = [theme isEqual:@"Dark"];
    NSColor *accent = [NSColor.controlAccentColor colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    return accent ? 0xff000000u | channel(accent.redComponent) << 16 |
        channel(accent.greenComponent) << 8 | channel(accent.blueComponent) : 0xff007affu;
}
