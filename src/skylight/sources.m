#import <AppKit/AppKit.h>
#import <dispatch/dispatch.h>

extern int SLSGetEventPort(int connection, mach_port_t *);
extern CFTypeRef SLEventCreateNextEvent(int connection);

extern void rb_screen_locked(bool locked);
extern void rb_appearance_changed(void);

extern void rb_sky_event(uint32_t, void *, size_t);
extern void rb_display_changed(void);
typedef void (*GlobalCallback)(uint32_t, void *, size_t, void *);
typedef void (*LocalCallback)(uint32_t, void *, size_t, void *, int);
extern int SLSRegisterNotifyProc(GlobalCallback, uint32_t, void *);
extern int SLSRemoveNotifyProc(GlobalCallback, uint32_t, void *);
extern int SLSRegisterConnectionNotifyProc(int, LocalCallback, uint32_t, void *);
extern int SLSRemoveConnectionNotifyProc(int, LocalCallback, uint32_t, void *);
extern int SLSRequestNotificationsForWindows(int, const uint32_t *, int);

// The global stream includes WindowManager backdrops and changes of active app
// or Space. Movement notifications come from the connection's subscribed windows.
static const struct { uint32_t id; bool global, required; } events[] = {
    {.id = 102}, {.id = 103}, {804, false, true}, {806, false, true}, {807, false, true},
    {808, false, true}, {.id = 811}, {815, false, true}, {816, false, true}, {1322, true, false},
    {1325, true, true}, {1326, true, true}, {.id = 1329}, {.id = 1334}, {.id = 1335},
    {1401, true, true}, {1508, true, true},
};
static const size_t eventCount = sizeof(events) / sizeof(events[0]);
static void global_event(uint32_t event, void *data, size_t size, __unused void *context) {
    rb_sky_event(event, data, size);
}
static void local_event(uint32_t event, void *data, size_t size, void *context, __unused int cid) {
    global_event(event, data, size, context);
}
static void display_changed(__unused CGDirectDisplayID display, __unused CGDisplayChangeSummaryFlags flags,
                            __unused void *context) { rb_display_changed(); }

static int subscribe(int cid, size_t index, bool enable) {
    if (events[index].global) {
        return (enable ? SLSRegisterNotifyProc : SLSRemoveNotifyProc)(global_event, events[index].id, NULL);
    }
    return (enable ? SLSRegisterConnectionNotifyProc : SLSRemoveConnectionNotifyProc)(cid, local_event, events[index].id, NULL);
}

@interface RBEventSources : NSObject {
@public
    int cid;
    uint32_t registered;
    bool monitorsDisplays;
    CFMachPortRef port;
    dispatch_source_t socket, interrupt, terminate;
}
@end

@implementation RBEventSources
- (void)locked:(NSNotification *)note { rb_screen_locked(true); }
- (void)unlocked:(NSNotification *)note { rb_screen_locked(false); }
- (void)appearance:(NSNotification *)note { rb_appearance_changed(); }
- (void)dealloc {
    if (monitorsDisplays) CGDisplayRemoveReconfigurationCallback(display_changed, NULL);
    for (size_t i = 0; i < eventCount; ++i)
        if (registered & (1u << i)) subscribe(cid, i, false);
    if (registered) SLSRequestNotificationsForWindows(cid, NULL, 0);
    [NSDistributedNotificationCenter.defaultCenter removeObserver:self];
    if (socket) dispatch_source_cancel(socket);
    if (interrupt) dispatch_source_cancel(interrupt);
    if (terminate) dispatch_source_cancel(terminate);
    if (port) {
        CFMachPortInvalidate(port);
        CFRelease(port);
    }
}
@end

static void drain(__unused CFMachPortRef port, __unused void *message, __unused CFIndex size, void *context) {
    CFTypeRef event;
    while ((event = SLEventCreateNextEvent((int)(intptr_t)context))) CFRelease(event);
}

static dispatch_source_t watch_signal(int number, void (*stop)(void)) {
    signal(number, SIG_IGN);
    dispatch_source_t source = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, number, 0, dispatch_get_main_queue());
    dispatch_source_set_event_handler(source, ^{ stop(); });
    dispatch_activate(source);
    return source;
}

id rb_open_sources(int connection, int fd, void (*command)(void), void (*stop)(void),
                   uint32_t *capabilities, const char **error) __attribute__((ns_returns_retained));
id rb_open_sources(int connection, int fd, void (*command)(void), void (*stop)(void), uint32_t *capabilities, const char **error) {
    RBEventSources *sources = [RBEventSources new];
    sources->cid = connection;
    mach_port_t nativePort;
    *error = "SkyLight event port unavailable";
    if (SLSGetEventPort(connection, &nativePort)) return nil;
    CFMachPortContext context = { .info = (void *)(intptr_t)connection };
    sources->port = CFMachPortCreateWithPort(NULL, nativePort, drain, &context, NULL);
    if (!sources->port) return nil;
    CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(NULL, sources->port, 0);
    if (!source) return nil;
    CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
    CFRelease(source);

    // AppKit uses this same Mach port. Install our drain before its WMBridge.
    *error = "AppKit initialization failed";
    if (!NSApplicationLoad()) return nil;

    *error = "cannot watch command socket";
    int watched = fcntl(fd, F_DUPFD_CLOEXEC, 0);
    if (watched < 0) return nil;
    sources->socket = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, watched, 0, dispatch_get_main_queue());
    if (!sources->socket) { close(watched); return nil; }
    dispatch_source_set_event_handler(sources->socket, ^{ command(); });
    dispatch_source_set_cancel_handler(sources->socket, ^{ close(watched); });
    dispatch_activate(sources->socket);
    sources->interrupt = watch_signal(SIGINT, stop);
    sources->terminate = watch_signal(SIGTERM, stop);

    for (size_t i = 0; i < eventCount; ++i) {
        int status = subscribe(connection, i, true);
        if (!status) sources->registered |= 1u << i;
        else if (events[i].required) {
            static char reason[96];
            snprintf(reason, sizeof(reason), "required notification %u unavailable (%d)", events[i].id, status);
            *error = reason;
            return nil;
        }
    }
    // Sleep suppression needs both sleep and wake callbacks.
    if ((sources->registered & 3) != 3) {
        for (size_t i = 0; i < 2; ++i)
            if (sources->registered & (1u << i)) subscribe(connection, i, false);
        sources->registered &= ~3u;
    }
    *error = "display callback registration failed";
    if (CGDisplayRegisterReconfigurationCallback(display_changed, NULL)) return nil;
    sources->monitorsDisplays = true;
    *capabilities = sources->registered;

    NSDistributedNotificationCenter *center = NSDistributedNotificationCenter.defaultCenter;
    NSDictionary *names = @{@"com.apple.screenIsLocked": @"locked:", @"com.apple.screenIsUnlocked": @"unlocked:",
                            @"AppleInterfaceThemeChangedNotification": @"appearance:", @"AppleColorPreferencesChangedNotification": @"appearance:"};
    for (NSString *name in names) {
        [center addObserver:sources selector:NSSelectorFromString(names[name]) name:name object:nil
         suspensionBehavior:NSNotificationSuspensionBehaviorDeliverImmediately];
    }
    return sources;
}
