// Run in an AppKit session from the repo root.
// clang -fobjc-arc -Iapps/work-desktop/src tests/e2e/verify-workbench-focus-mac.m -framework AppKit -framework UserNotifications -o /tmp/work-focus && /tmp/work-focus
#import "macos.m"
#include <assert.h>

@interface TestCanvas : NSView
@property(nonatomic) NSUInteger keys;
@end

@implementation TestCanvas
- (void)keyDown:(NSEvent *)event { self.keys++; }
- (void)mouseDown:(NSEvent *)event {}
@end

static void typeKey(NSWindow *window) {
    [NSApp sendEvent:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:window.windowNumber context:nil characters:@"x" charactersIgnoringModifiers:@"x"
        isARepeat:NO keyCode:7]];
}

static void click(NSWindow *window, NSPoint location) {
    NSEventType types[] = {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseUp};
    for (int i = 0; i < 2; i++) {
        [NSApp sendEvent:[NSEvent mouseEventWithType:types[i] location:location modifierFlags:0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
            context:nil eventNumber:1 clickCount:1 pressure:1]];
    }
}

int main(void) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [app finishLaunching];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 400, 200)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        TestCanvas *host = [[TestCanvas alloc] initWithFrame:window.contentView.bounds];
        TestCanvas *child = [[TestCanvas alloc] initWithFrame:NSMakeRect(200, 0, 200, 200)];
        [window.contentView addSubview:host];
        [host addSubview:child];
        install_workbench_focus(host);
        [window makeKeyAndOrderFront:nil];

        // Hiding a focused preview leaves the NSWindow as the keyboard target.
        [window makeFirstResponder:child];
        child.hidden = YES;
        assert(window.firstResponder == window);
        typeKey(window);
        assert(window.firstResponder == host && host.keys == 1);

        child.hidden = NO;
        [window makeFirstResponder:child];
        click(window, NSMakePoint(300, 100));
        typeKey(window);
        assert(window.firstResponder == child && child.keys == 1);
        click(window, NSMakePoint(100, 100));
        assert(window.firstResponder == host);
        typeKey(window);
        assert(host.keys == 2 && child.keys == 1);
    }
}
