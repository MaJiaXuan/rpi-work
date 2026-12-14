// Run in an AppKit session via desktop-tools.py --native-browser.
#import "browser_mac.m"
#import <objc/runtime.h>
#include <assert.h>
static NSURL *opened;
static NSData *captured;
static BOOL completed, succeeded;

static BOOL recordOpen(id workspace, SEL command, NSURL *url) {
    opened = url;
    return YES;
}

// Use a private pasteboard for native cut, copy and paste without touching the user's clipboard.
static NSPasteboard *testBoard;
static NSPasteboard *privateBoard(id receiver, SEL command) { return testBoard; }

static void sendCommand(NSWindow *window, NSString *key, unsigned short code) {
    NSEventModifierFlags modifiers = NSEventModifierFlagCommand;
    if ([key isEqualToString:@"Z"]) modifiers |= NSEventModifierFlagShift;
    [NSApp sendEvent:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:modifiers timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:window.windowNumber context:nil characters:key charactersIgnoringModifiers:key
        isARepeat:NO keyCode:code]];
    // Finish the field editor's undo group between keystrokes.
    [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
}

static void checkAddressEditing(WorkBrowser *browser) {
    NSWindow *window = browser.window;
    [window makeKeyAndOrderFront:nil];
    [browser.address selectText:nil];
    NSTextView *editor = (NSTextView *)browser.address.currentEditor;
    assert(editor && editor == window.firstResponder);
    testBoard = [NSPasteboard pasteboardWithUniqueName];
    Method method = class_getClassMethod(NSPasteboard.class, @selector(generalPasteboard));
    IMP original = method_setImplementation(method, (IMP)privateBoard);
    assert(testBoard && NSPasteboard.generalPasteboard == testBoard);
    NSString *url = browser.page.URL.absoluteString;
    editor.selectedRange = NSMakeRange(0, 0);
    sendCommand(window, @"a", 0);
    assert(NSEqualRanges(editor.selectedRange, NSMakeRange(0, url.length)));
    sendCommand(window, @"c", 8);
    assert([[testBoard stringForType:NSPasteboardTypeString] isEqualToString:url]);
    editor.selectedRange = NSMakeRange(0, 4);
    sendCommand(window, @"c", 8);
    assert([[testBoard stringForType:NSPasteboardTypeString] isEqualToString:@"http"]);
    editor.selectedRange = NSMakeRange(0, 7);
    sendCommand(window, @"x", 7);
    assert([[testBoard stringForType:NSPasteboardTypeString] isEqualToString:@"http://"]);
    assert([editor.string isEqualToString:[url substringFromIndex:7]]);
    sendCommand(window, @"z", 6);
    assert([editor.string isEqualToString:url]);
    sendCommand(window, @"Z", 6);
    assert([editor.string isEqualToString:[url substringFromIndex:7]]);
    sendCommand(window, @"v", 9);
    assert([editor.string isEqualToString:url]);
    sendCommand(window, @"z", 6);
    assert([editor.string isEqualToString:[url substringFromIndex:7]]);
    sendCommand(window, @"Z", 6);
    assert([editor.string isEqualToString:url]);
    assert([browser.page.URL.absoluteString isEqualToString:url]);
    method_setImplementation(method, original);
    [testBoard releaseGlobally];
    testBoard = nil;
    [window makeFirstResponder:browser.page];
}

static void finish(void *context, bool success, const uint8_t *bytes, size_t length) {
    NSData *data = bytes ? [NSData dataWithBytes:bytes length:length] : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        captured = data;
        succeeded = success;
        completed = YES;
    });
}

static void waitFor(BOOL (^ready)(void)) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:12];
    while (!ready() && deadline.timeIntervalSinceNow > 0) {
        [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    }
    assert(ready());
}

static void gesture(void *view, NSString *script, NSString *args) {
    completed = NO;
    work_browser_gesture(view, [NSString stringWithFormat:@"%@(%@)", script, args].UTF8String, NULL, finish);
    waitFor(^BOOL { return completed; });
    assert(succeeded);
}

static NSData *snapshot(void *view) {
    completed = NO;
    work_browser_snapshot(view, NULL, finish);
    waitFor(^BOOL { return completed; });
    assert(succeeded && captured.length > 100);
    return captured;
}

static id evaluate(WKWebView *page, NSString *script) {
    __block BOOL done = NO;
    __block id value;
    [page evaluateJavaScript:script completionHandler:^(id result, NSError *error) {
        NSCAssert(!error, @"JavaScript failed: %@", error.localizedDescription);
        value = result;
        done = YES;
    }];
    waitFor(^BOOL { return done; });
    return value;
}

static void checkImageUpload(WorkBrowser *browser) {
    assert([browser.page.UIDelegate respondsToSelector:@selector(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:)]);
    evaluate(browser.page, @"(() => { const el = document.createElement('input'); el.type='file'; el.hidden=true;"
        "el.id='upload-fixture'; el.accept='.png'; document.body.append(el); window.uploadEvents=[];"
        "for(const type of ['input','change']) el.addEventListener(type, () => uploadEvents.push(type)); })()");
    NSString *script = [NSString stringWithContentsOfFile:@"apps/work-desktop/src/browser_upload.js"
        encoding:NSUTF8StringEncoding error:NULL];
    assert(script);
    for (NSString *expected in @[@"ready", @"attached"]) {
        NSString *image = [expected isEqual:@"ready"] ? @"null" :
            @"{name:'fixture.png',type:'image/png',data:'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='}";
        NSString *call = [NSString stringWithFormat:@"%@({token:'test',url:location.href,selector:'#upload-fixture',image:%@})", script, image];
        completed = NO;
        work_browser_page_operation((__bridge void *)browser, call.UTF8String, NULL, finish);
        waitFor(^BOOL { return completed; });
        assert(succeeded && [captured isEqual:[expected dataUsingEncoding:NSUTF8StringEncoding]]);
    }
    assert([evaluate(browser.page, @"(() => { const el=document.querySelector('#upload-fixture');"
        "const file=el.files[0]; el.remove(); return file.name==='fixture.png' && file.type==='image/png' && "
        "file.size===68 && uploadEvents.join(',')==='input,change'; })()") boolValue]);
}

static NSString *nativePageCall(WorkBrowser *browser, NSString *call) {
    completed = NO;
    work_browser_page_operation((__bridge void *)browser, call.UTF8String, NULL, finish);
    waitFor(^BOOL { return completed; });
    assert(succeeded);
    return [[NSString alloc] initWithData:captured encoding:NSUTF8StringEncoding];
}

static NSString *pageOperation(WorkBrowser *browser, NSString *file, NSString *args) {
    NSString *script = [NSString stringWithContentsOfFile:[@"apps/work-desktop/src/" stringByAppendingString:file]
        encoding:NSUTF8StringEncoding error:NULL];
    assert(script);
    NSString *call = [NSString stringWithFormat:@"%@(%@)", script, args];
    return nativePageCall(browser, call);
}

static void checkAutomation(WorkBrowser *browser) {
    evaluate(browser.page, @"(() => { const button = document.querySelector('button'); window.keys=[];"
        "button.onkeydown=e=>keys.push(e.shiftKey && e.key); button.onmouseenter=()=>keys.push('hover');"
        "document.body.insertAdjacentHTML('beforeend','<input hidden multiple type=file id=batch><a id=report href=/next>report</a>'); })()");
    NSString *dom = @"browser_dom.js";
    assert([pageOperation(browser, dom, @"{kind:'press',selector:'button',key:'Shift+Tab'}") containsString:@"press_dispatched"]);
    assert([pageOperation(browser, dom, @"{kind:'hover',selector:'button'}") containsString:@"hover_dispatched"]);
    assert([evaluate(browser.page, @"keys.includes('Tab') && keys.includes('hover')") boolValue]);
    NSString *upload = @"browser_upload.js";
    NSString *params = @"{token:'batch',origin:location.origin,url:location.href,selector:'#batch',count:2";
    assert([pageOperation(browser, upload, [params stringByAppendingString:@"}"]) isEqual:@"ready"]);
    NSString *files = @",files:[{name:'a.pdf',type:'application/pdf',data:'YQ=='},{name:'b.csv',type:'text/csv',data:'YmI='}]}";
    assert([pageOperation(browser, upload, [params stringByAppendingString:files]) isEqual:@"attached"]);
    assert([evaluate(browser.page, @"Array.from(document.querySelector('#batch').files,f=>f.name+f.size).join(',')==='a.pdf1,b.csv2'") boolValue]);
    NSString *request = @"{key:'fixtureTransfer',url:location.href,selector:'#report',limit:4096,chunk:4096,timeout:10000}";
    assert([pageOperation(browser, @"browser_download/page.js", request) isEqual:@"pending"]);
    // Poll in the same isolated WKContentWorld as the Rust host.
    waitFor(^BOOL { return ![nativePageCall(browser, @"window.fixtureTransfer(0)") isEqual:@"pending"]; });
    assert([nativePageCall(browser, @"atob(window.fixtureTransfer(0).slice(5))") containsString:@"Next"]);
    assert([nativePageCall(browser, @"window.fixtureTransfer('finish')") isEqual:@"done"]);
    evaluate(browser.page, @"document.querySelector('#batch').remove();document.querySelector('#report').remove()");
    NSLog(@"Passed native WebKit key, hover, multi-file input and same-origin download checks");
}

static void expectLogin(WKWebView *page, NSString *key, NSString *expected) {
    NSArray *state = evaluate(page, [NSString stringWithFormat:
        @"[document.cookie.split('; ').find(c => c.startsWith('%@=')) || '', localStorage.getItem('%@') || '']", key, key]);
    NSString *cookie = expected.length ? [NSString stringWithFormat:@"%@=%@", key, expected] : @"";
    NSArray *want = @[cookie, expected];
    NSCAssert([state isEqual:want], @"Expected %@ cookie and localStorage, got %@", expected, state);
}

static void setLogin(WKWebView *page, NSString *key, NSString *value) {
    evaluate(page, [NSString stringWithFormat:@"document.cookie = '%@=%@; Path=/browser-check; Max-Age=3600';"
        @"localStorage.setItem('%@','%@')", key, value, key, value]);
}

static WorkBrowser *openProfileTab(NSView *host, const char *url, const char *storeUUID) {
    void *view = work_browser_create_profile(NULL, NULL, "", storeUUID);
    assert(view);
    WorkBrowser *browser = (__bridge WorkBrowser *)view;
    if (@available(macOS 14.0, *)) {
        WKWebsiteDataStore *store = browser.page.configuration.websiteDataStore;
        assert(store.persistent);
        if (storeUUID) {
            assert([store.identifier isEqual:[[NSUUID alloc] initWithUUIDString:@(storeUUID)]]);
        } else {
            assert(store.identifier == nil);
        }
    }
    work_browser_mount(view, (__bridge void *)host, 0, 0, 640, 480, false, 1, true);
    work_browser_navigate(view, url);
    waitFor(^BOOL { return browser.hasLoadedPage; });
    assert([browser.page.URL.absoluteString isEqualToString:@(url)]);
    return browser;
}

static void checkProfiles(NSView *host, const char *url, NSString *key, BOOL restore,
                          const char *firstAccount, const char *secondAccount) {
    const char *stores[] = {NULL, "8470D145-6BD3-46A3-809D-5B60AA95B603", firstAccount, secondAccount};
    NSArray<NSString *> *values = @[@"personal", @"legacyWork", @"firstAccount", @"secondAccount"];
    assert(!work_browser_create_profile(NULL, NULL, "", ""));
    assert(!work_browser_create_profile(NULL, NULL, "", "invalid-uuid"));
    if (@available(macOS 14.0, *)) {
        assert(work_browser_supports_work_profile());
    } else {
        assert(!work_browser_supports_work_profile());
        for (NSUInteger i = 1; i < values.count; i++) {
            assert(!work_browser_create_profile(NULL, NULL, "", stores[i]));
        }
        NSLog(@"Skipping named profile storage checks on macOS prior to 14");
        return;
    }
    NSMutableArray<WorkBrowser *> *tabs = [NSMutableArray array];
    for (NSUInteger i = 0; i < values.count; i++) {
        WorkBrowser *tab = openProfileTab(host, url, stores[i]);
        [tabs addObject:tab];
        if (!restore) {
            expectLogin(tab.page, key, @"");
            setLogin(tab.page, key, values[i]);
        }
    }
    for (NSUInteger i = 0; i < values.count; i++) {
        expectLogin(tabs[i].page, key, values[i]);
        if (!restore) {
            WorkBrowser *secondTab = openProfileTab(host, url, stores[i]);
            expectLogin(secondTab.page, key, values[i]);
            work_browser_destroy((__bridge void *)secondTab);
        }
    }
    for (WorkBrowser *tab in tabs) {
        if (restore) {
            evaluate(tab.page, [NSString stringWithFormat:@"document.cookie = '%@=; Path=/browser-check; Max-Age=0';"
                @"localStorage.removeItem('%@')", key, key]);
        }
        work_browser_destroy((__bridge void *)tab);
    }
    NSLog(@"Passed same-origin cookie and localStorage checks for four profiles %@", restore ? @"after restart" : @"across tabs");
}

static void removed(void *context, bool success) {
    assert(!completed);
    succeeded = success;
    completed = YES;
}

static void removeFixture(NSString *identifier) {
    completed = NO;
    work_browser_clean_profile(identifier.UTF8String, true, NULL, removed);
    waitFor(^BOOL { return completed; });
    assert(succeeded);
}

static void checkRemoval(NSView *host, const char *url, NSString *key) {
    if (@available(macOS 14.0, *)) {
        // Only identifiers freshly allocated by this test are ever sent for removal.
        NSString *first = NSUUID.UUID.UUIDString;
        NSString *second = NSUUID.UUID.UUIDString;
        for (NSString *reserved in @[@"", @"invalid", workStoreUUID]) {
            completed = NO;
            work_browser_clean_profile(reserved.UTF8String, true, NULL, removed);
            assert(completed && !succeeded);
        }
        completed = NO;
        work_browser_clean_profile(NULL, true, NULL, removed);
        assert(completed && !succeeded);
        completed = NO;
        work_browser_clean_profile("invalid", false, NULL, removed);
        assert(completed && !succeeded);
        @autoreleasepool {
            WorkBrowser *tab = openProfileTab(host, url, first.UTF8String);
            setLogin(tab.page, key, @"delete");
            expectLogin(tab.page, key, @"delete");
            work_browser_destroy((__bridge void *)tab);
        }
        @autoreleasepool {
            WorkBrowser *other = openProfileTab(host, url, second.UTF8String);
            setLogin(other.page, key, @"keep");
            completed = NO;
            work_browser_clean_profile(first.UTF8String, false, NULL, removed);
            waitFor(^BOOL { return completed; });
            assert(succeeded);
            @autoreleasepool {
                WorkBrowser *cleared = openProfileTab(host, url, first.UTF8String);
                expectLogin(cleared.page, key, @"");
                expectLogin(other.page, key, @"keep");
                setLogin(cleared.page, key, @"reused");
                work_browser_destroy((__bridge void *)cleared);
            }
            NSLog(@"Passed in-place cookie and storage cleanup without affecting a sibling");
            removeFixture(first);
            WorkBrowser *fresh = openProfileTab(host, url, first.UTF8String);
            expectLogin(fresh.page, key, @"");
            expectLogin(other.page, key, @"keep");
            work_browser_destroy((__bridge void *)fresh);
            work_browser_destroy((__bridge void *)other);
        }
        [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.3]];
        removeFixture(first);
        removeFixture(second);
        NSLog(@"Passed isolated WebKit profile removal and sibling preservation");
    }
}

int main(int argc, const char **argv) {
    assert(argc == 7 || (argc == 3 && strcmp(argv[1], "remove") == 0));
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [app finishLaunching];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 640, 480)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        window.title = @"WorkrPi browser regression";
        [window orderFront:nil];
        if (argc == 3) {
            checkRemoval(window.contentView, argv[2], @"rpiRemovalFixture");
            return 0;
        }
        NSString *key = [@"rpiFixture" stringByAppendingString:@(argv[3])];
        if (strcmp(argv[4], "restore") == 0) {
            checkProfiles(window.contentView, argv[2], key, YES, argv[5], argv[6]);
            checkRemoval(window.contentView, argv[2], key);
            return 0;
        }
        assert(strcmp(argv[4], "seed") == 0);
        void *view = work_browser_create_profile(NULL, NULL, "", NULL);
        assert(view);
        WorkBrowser *browser = (__bridge WorkBrowser *)view;
        void *host = (__bridge void *)window.contentView;
        for (NSNumber *size in @[@220, @320, @430, @640]) {
            CGFloat width = size.doubleValue;
            work_browser_mount(view, host, 0, 0, width, 480, false, 1, true);
            [browser layoutSubtreeIfNeeded];
            assert(browser.more.hidden == (width >= 570));
            assert(NSWidth(browser.address.frame) >= 72);
            assert(NSMinY(browser.page.frame) == NSMaxY(browser.toolbar.frame));
            for (NSView *a in browser.toolbar.subviews) {
                if (a.hidden || a == browser.divider) continue;
                assert(NSContainsRect(browser.toolbar.bounds, a.frame));
                for (NSView *b in browser.toolbar.subviews) {
                    if (a != b && !b.hidden && b != browser.divider) assert(!NSIntersectsRect(a.frame, b.frame));
                }
            }
        }
        uint32_t width = 0, height = 0;
        assert(!work_browser_page_size(view, &width, &height) && !work_browser_open_external(view));
        assert(!work_browser_open_devtools(view));
        NSURL *url = [NSURL URLWithString:@(argv[2])];
        work_browser_navigate(view, argv[2]);
        waitFor(^BOOL { return browser.hasLoadedPage; });
        assert(work_browser_page_size(view, &width, &height) && width == 640 && height == 440);
        checkImageUpload(browser);
        checkAutomation(browser);
        checkAddressEditing(browser);
        work_browser_set_mobile(view, true);
        assert(work_browser_page_size(view, &width, &height) && width == 390 && height == 440);
        Method method = class_getInstanceMethod(NSWorkspace.class, @selector(openURL:));
        IMP original = method_setImplementation(method, (IMP)recordOpen);
        assert(work_browser_open_external(view) && [opened isEqual:url]);
        method_setImplementation(method, original);
        NSString *script = [NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:NULL];
        assert(script);
        NSData *first = snapshot(view);
        gesture(view, script, @"{kind:'click',x:20,y:20,width:390,height:440}");
        gesture(view, script, @"{kind:'scroll',dx:0,dy:900}");
        NSData *second = snapshot(view);
        assert(![first isEqual:second]);
        assert(work_browser_annotation(view, true, 1) && browser.annotationToken);
        assert(work_browser_annotation(view, false, 1) && !browser.annotationToken);
        work_browser_set_mobile(view, false);
        assert(work_browser_page_size(view, &width, &height) && width == 640);
        assert(work_browser_open_devtools(view));
        id inspector = [browser.page _inspector];
        waitFor(^BOOL { return [inspector isVisible]; });
        assert(work_browser_open_devtools(view) && [browser.page _inspector] == inspector);
        [inspector close];
        waitFor(^BOOL { return ![inspector isVisible]; });
        NSLog(@"Passed native Web Inspector open, reuse and close");
        work_browser_hide(view);
        assert(!work_browser_open_devtools(view));
        assert(!work_browser_page_size(view, &width, &height));
        work_browser_destroy(view);
        NSLog(@"Passed address editing, browser layout at four widths, external URL, mobile snapshot, gestures, annotation and hide");
        checkProfiles(window.contentView, argv[2], key, NO, argv[5], argv[6]);
    }
}
