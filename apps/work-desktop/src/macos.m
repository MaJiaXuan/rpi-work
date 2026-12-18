#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#import <UserNotifications/UserNotifications.h>
#include <stdbool.h>
#include <stddef.h>

static __weak NSWindow *workbenchWindow;
static __weak NSView *workbenchView;
static NSStatusItem *workbenchStatusItem;
static NSApplicationActivationPolicy foregroundPolicy;
static bool backgroundMode;
static void (*openBackgroundMode)(void);

// GPUI tracks focus within a single NSView. When a native child loses focus,
// AppKit can leave the window itself as first responder even with a GPUI caret.
static void install_workbench_focus(NSView *view) {
    workbenchView = view;
    static id monitor;
    if (monitor) return;
    monitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown | NSEventMaskKeyDown
        handler:^NSEvent *(NSEvent *event) {
            NSView *host = workbenchView;
            NSWindow *window = host.window;
            if (!window || event.window != window || window.firstResponder == host) return event;
            if (event.type == NSEventTypeLeftMouseDown) {
                // Leave clicks inside native previews, web pages and address fields alone.
                NSView *content = window.contentView;
                NSPoint point = [content.superview convertPoint:event.locationInWindow fromView:nil];
                if ([content hitTest:point] != host) return event;
            } else if (window.firstResponder && window.firstResponder != window) {
                return event;
            }
            [window makeFirstResponder:host];
            return event;
        }];
}

// The Dock and status menu send terminate: directly, bypassing GPUI actions.
// Let AppKit wait for the editor guard's answer, including during logout.
static void (*requestQuit)(void);
static bool approvedTermination;

static NSApplicationTerminateReply work_should_terminate(id delegate, SEL selector, NSApplication *app) {
    (void)delegate;
    (void)selector;
    (void)app;
    if (approvedTermination) {
        approvedTermination = false;
        return NSTerminateNow;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        requestQuit();
    });
    return NSTerminateLater;
}

void work_mac_guard_termination(void (*request)(void)) {
    requestQuit = request;
    SEL selector = @selector(applicationShouldTerminate:);
    Class delegate = object_getClass(NSApp.delegate);
    if (!delegate || [NSApp.delegate respondsToSelector:selector]) return;
    struct objc_method_description method = protocol_getMethodDescription(
        @protocol(NSApplicationDelegate), selector, NO, YES);
    if (method.types) class_addMethod(delegate, selector, (IMP)work_should_terminate, method.types);
}

void work_mac_reply_to_termination(bool approved) {
    // The window close callbacks must run after GPUI releases its App borrow.
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp replyToApplicationShouldTerminate:approved];
    });
}

void work_mac_approve_termination(void) {
    approvedTermination = true;
}

void work_mac_show_workbench(void);

@interface WorkNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation WorkNotificationDelegate
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    // A test notification can be requested while the settings window is active.
    completion(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completion {
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
            work_mac_show_workbench();
        }
        completion();
    });
}
@end

static WorkNotificationDelegate *notificationDelegate;

void work_mac_install_notifications(void) {
    if (!NSBundle.mainBundle.bundleIdentifier.length) return;
    notificationDelegate = [WorkNotificationDelegate new];
    UNUserNotificationCenter.currentNotificationCenter.delegate = notificationDelegate;
}

static bool notification_permission_error(NSError *error) {
    return [error.domain isEqualToString:UNErrorDomain] && error.code == UNErrorCodeNotificationsNotAllowed;
}

// Empty text only checks permission. Only explicit settings actions may prompt.
// Returning false leaves ownership of context with the caller. Otherwise report once.
bool work_mac_notify(const char *bytes, size_t length, bool allow_prompt, void *context,
                     void (*report)(void *, bool, bool)) {
    if (!notificationDelegate) return false;
    NSString *message = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    void (^finish)(NSError *) = ^(NSError *error) {
        bool denied = notification_permission_error(error);
        if (error && !denied) {
            NSLog(@"WorkrPi notification failed (%@/%ld)", error.domain, (long)error.code);
        }
        report(context, error == nil, denied);
    };
    void (^submit)(void) = ^{
        if (!length) {
            finish(nil);
            return;
        }
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = @"WorkrPi";
        content.body = message;
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:NSUUID.UUID.UUIDString
                                                                                content:content
                                                                                trigger:nil];
        [center addNotificationRequest:request withCompletionHandler:finish];
    };
    [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        switch (settings.authorizationStatus) {
            case UNAuthorizationStatusAuthorized:
            case UNAuthorizationStatusProvisional:
                submit();
                break;
            case UNAuthorizationStatusNotDetermined:
                if (allow_prompt) {
                    [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert completionHandler:^(BOOL allowed, NSError *error) {
                        if (error) finish(error);
                        else if (allowed) submit();
                        else report(context, false, true);
                    }];
                    break;
                }
                // Fall through for unattended delivery without authorization.
            case UNAuthorizationStatusDenied:
                report(context, false, true);
                break;
            default:
                report(context, false, false);
                break;
        }
    }];
    return true;
}

// Display links may keep ticking for a window that was visible at lock time.
static bool sessionLocked;
void work_mac_observe_visibility(void (*refresh)(void)) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSDistributedNotificationCenter *center = NSDistributedNotificationCenter.defaultCenter;
        for (NSString *name in @[@"com.apple.screenIsLocked", @"com.apple.screenIsUnlocked"]) {
            [center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                    sessionLocked = [note.name isEqualToString:@"com.apple.screenIsLocked"];
                    dispatch_async(dispatch_get_main_queue(), ^{ refresh(); });
                }];
        }
        [NSNotificationCenter.defaultCenter addObserverForName:NSWindowDidChangeOcclusionStateNotification
            object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
                NSWindow *window = note.object;
                if (window.occlusionState & NSWindowOcclusionStateVisible) {
                    dispatch_async(dispatch_get_main_queue(), ^{ refresh(); });
                }
            }];
    });
}

bool work_mac_can_animate(void *view) {
    NSWindow *window = ((__bridge NSView *)view).window;
    return !sessionLocked && !NSApp.hidden && window.visible && !window.miniaturized
        && (window.occlusionState & NSWindowOcclusionStateVisible);
}

double work_mac_double_click_interval(void) {
    return NSEvent.doubleClickInterval;
}

static void show_window(NSWindow *window) {
    if (!window) return;
    workbenchWindow = window;

    if (backgroundMode) {
        [NSApp setActivationPolicy:foregroundPolicy];
        backgroundMode = false;
    }
    [NSApp unhideWithoutActivation];
    if (window.miniaturized) [window deminiaturize:nil];
    [NSApp activateIgnoringOtherApps:YES];
    [window makeKeyAndOrderFront:nil];
}

void work_mac_show_workbench(void) {
    show_window(workbenchWindow);
}

void work_mac_show_window(void *view) {
    show_window(((__bridge NSView *)view).window);
}

bool work_mac_enter_background(void *view) {
    NSWindow *window = ((__bridge NSView *)view).window;
    if (!workbenchStatusItem.visible || !window) return false;
    workbenchWindow = window;
    if (!backgroundMode) {
        foregroundPolicy = NSApp.activationPolicy;
        backgroundMode = true;
        [NSApp hide:nil];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    }
    return true;
}

bool work_mac_hide_window(void *view) {
    NSWindow *window = ((__bridge NSView *)view).window;
    if (!workbenchStatusItem.visible || !window) return false;
    workbenchWindow = window;
    [window orderOut:nil];
    return true;
}

@interface WorkStatusMenuTarget : NSObject
- (void)showWorkbench:(id)sender;
- (void)openBackgroundMode:(id)sender;
@end

@implementation WorkStatusMenuTarget
- (void)showWorkbench:(id)sender {
    work_mac_show_workbench();
}

- (void)openBackgroundMode:(id)sender {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (openBackgroundMode) openBackgroundMode();
    });
}
@end

static NSImage *work_mac_image_from_bytes(const unsigned char *bytes, size_t length, CGFloat points) {
    NSData *data = [NSData dataWithBytes:bytes length:length];
    NSImage *image = [[NSImage alloc] initWithData:data];
    if (!image) return nil;
    image.size = NSMakeSize(points, points);
    return image;
}

bool work_mac_install_icons(
    void *view,
    const unsigned char *dock_bytes,
    size_t dock_length,
    const unsigned char *menu_bytes,
    size_t menu_length,
    void (*open_background_mode)(void)
) {
    NSWindow *window = ((__bridge NSView *)view).window;
    if (!window) return false;
    workbenchWindow = window;
    install_workbench_focus((__bridge NSView *)view);
    openBackgroundMode = open_background_mode;
    if (workbenchStatusItem) return true;

    NSImage *dockImage = work_mac_image_from_bytes(dock_bytes, dock_length, 128);
    NSImage *menuImage = work_mac_image_from_bytes(menu_bytes, menu_length, 18);
    if (!dockImage || !menuImage) return false;
    NSApp.applicationIconImage = dockImage;
    menuImage.template = NO;

    NSStatusBar *bar = NSStatusBar.systemStatusBar;
    NSStatusItem *item = [bar statusItemWithLength:NSSquareStatusItemLength];
    NSStatusBarButton *button = item.button;
    if (!button) {
        if (item) [bar removeStatusItem:item];
        return false;
    }
    button.image = menuImage;
    button.toolTip = @"WorkrPi";
    [button setAccessibilityLabel:@"WorkrPi"];

    static WorkStatusMenuTarget *target;
    target = [WorkStatusMenuTarget new];
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"WorkrPi"];
    NSMenuItem *show = [menu addItemWithTitle:@"显示工作窗口" action:@selector(showWorkbench:) keyEquivalent:@""];
    show.target = target;
    NSMenuItem *background = [menu addItemWithTitle:@"进入后台模式…" action:@selector(openBackgroundMode:) keyEquivalent:@""];
    background.target = target;
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *quit = [menu addItemWithTitle:@"退出 WorkrPi" action:@selector(terminate:) keyEquivalent:@""];
    quit.target = NSApp;
    item.menu = menu;
    workbenchStatusItem = item;
    return true;
}
