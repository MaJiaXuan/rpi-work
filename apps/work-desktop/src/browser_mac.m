#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <stdbool.h>
#include <stdint.h>

static NSURL *previewURL(NSString *address) {
    NSCharacterSet *invalid = NSCharacterSet.whitespaceAndNewlineCharacterSet;
    if ([address rangeOfCharacterFromSet:invalid].location != NSNotFound ||
        [address rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound ||
        [address containsString:@"\\"]) {
        return nil;
    }
    NSURLComponents *parts = [NSURLComponents componentsWithString:address];
    NSString *scheme = parts.scheme.lowercaseString;
    if ((![scheme isEqualToString:@"http"] && ![scheme isEqualToString:@"https"]) ||
        !parts.host.length || parts.user != nil || parts.password != nil) {
        return nil;
    }
    return parts.URL;
}

typedef void (*WorkAnnotationSelected)(const void *, uint64_t, const char *);

static WKContentWorld *annotationWorld(void) {
    return [WKContentWorld worldWithName:@"RPI Work Annotation"];
}

static NSString *annotationScript(NSNumber *token) {
    return [NSString stringWithFormat:@"(() => {"
        "window.workStopAnnotation?.();"
        "const overlay = document.createElement('div');"
        "overlay.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;outline:2px solid #477cda;background:#477cda0b;display:none';"
        "document.documentElement.append(overlay);"
        "const target = e => e.target instanceof Element"
        "  ? e.target.closest('h1,h2,h3,h4,p,button,a,label,input,textarea,select,pre,code,img,[role=button]') || e.target"
        "  : null;"
        "const move = e => {"
        "  const node = target(e);"
        "  if (!e.isTrusted || !node) return;"
        "  const r = node.getBoundingClientRect();"
        "  Object.assign(overlay.style, {display:'block',left:r.left+'px',top:r.top+'px',width:r.width+'px',height:r.height+'px'});"
        "};"
        "const hide = () => overlay.style.display = 'none';"
        "const stop = () => {"
        "  overlay.remove();"
        "  window.removeEventListener('pointermove', move, true);"
        "  window.removeEventListener('pointerdown', move, true);"
        "  window.removeEventListener('scroll', hide, true);"
        "  window.removeEventListener('click', pick, true);"
        "  window.removeEventListener('keydown', key, true);"
        "  delete window.workStopAnnotation;"
        "};"
        "const report = payload => {"
        "  stop();"
        "  window.webkit.messageHandlers.workAnnotation.postMessage({token:%@, ...payload});"
        "};"
        "const pick = e => {"
        "  const node = target(e);"
        "  if (!e.isTrusted || !node) return;"
        "  e.preventDefault();"
        "  e.stopImmediatePropagation();"
        "  const editable = 'input,textarea,select,[contenteditable]';"
        "  const text = node.closest(editable) || node.querySelector(editable)"
        "    ? '' : Array.from((node.innerText || '').trim()).slice(0,40).join('');"
        "  report({tag: node.localName, text});"
        "};"
        "const key = e => {"
        "  if (!e.isTrusted || e.key !== 'Escape') return;"
        "  e.preventDefault();"
        "  e.stopImmediatePropagation();"
        "  report({});"
        "};"
        "window.workStopAnnotation = stop;"
        "window.addEventListener('pointermove', move, true);"
        "window.addEventListener('pointerdown', move, true);"
        "window.addEventListener('scroll', hide, true);"
        "window.addEventListener('click', pick, true);"
        "window.addEventListener('keydown', key, true);"
        "})();", token];
}

@interface WorkBrowser : NSView <WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler>
@property(nonatomic, strong) WKWebView *page;
@property(nonatomic, strong) NSTextField *address;
@property(nonatomic, strong) id addressKeyMonitor;
@property(nonatomic, strong) NSTextField *status;
@property(nonatomic, strong) NSButton *back;
@property(nonatomic, strong) NSButton *forward;
@property(nonatomic, strong) NSButton *reload;
@property(nonatomic, strong) NSButton *annotate;
@property(nonatomic, copy) NSNumber *annotationToken;
@property(nonatomic) uint64_t annotationScope;
@property(nonatomic) uint64_t annotationCounter;
@property(nonatomic) BOOL annotatable;
@property(nonatomic) const void *selectionContext;
@property(nonatomic) WorkAnnotationSelected selectionCallback;
@property(nonatomic, strong) NSView *toolbar;
@property(nonatomic, strong) NSView *addressWell;
@property(nonatomic, strong) NSImageView *addressIcon;
@property(nonatomic, strong) NSView *divider;
@property(nonatomic, strong) NSPopUpButton *more;
@property(nonatomic, strong) NSMenuItem *externalItem;
@property(nonatomic, strong) NSMenuItem *fitItem;
@property(nonatomic, strong) NSMenuItem *mobileItem;
@property(nonatomic, strong) NSMenuItem *forwardItem;
@property(nonatomic, strong) NSMenuItem *backItem;
@property(nonatomic, strong) NSMenuItem *reloadItem;
@property(nonatomic, strong) NSMenuItem *annotationItem;
@property(nonatomic, strong) NSButton *openExternally;
@property(nonatomic, strong) NSSegmentedControl *viewport;
@property(nonatomic, strong) WKNavigation *navigation;
@property(nonatomic, copy) NSURL *retryURL;
@property(nonatomic) BOOL hasLoadedPage;
@property(nonatomic) BOOL canRevealPage;
@end

@implementation WorkBrowser

- (BOOL)isFlipped { return YES; }

- (NSButton *)button:(NSString *)symbol label:(NSString *)label action:(SEL)action {
    NSButton *button = [NSButton buttonWithImage:[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:label]
                                          target:self action:action];
    button.toolTip = label;
    button.accessibilityLabel = label;
    button.imagePosition = NSImageOnly;
    button.bezelStyle = NSBezelStyleTexturedRounded;
    button.bordered = NO;
    [self.toolbar addSubview:button];
    return button;
}

- (instancetype)initWithDataStore:(WKWebsiteDataStore *)store {
    self = [super initWithFrame:NSZeroRect];
    if (!self) return nil;
    self.wantsLayer = YES;
    self.layer.masksToBounds = YES;
    self.toolbar = [NSView new];
    self.toolbar.wantsLayer = YES;
    [self addSubview:self.toolbar];
    self.back = [self button:@"chevron.left" label:@"后退" action:@selector(goBack:)];
    self.forward = [self button:@"chevron.right" label:@"前进" action:@selector(goForward:)];
    self.reload = [self button:@"arrow.clockwise" label:@"刷新网页" action:@selector(reloadPage:)];
    self.annotate = [self button:@"bubble.left" label:@"批注" action:@selector(toggleAnnotation:)];
    [self.annotate setButtonType:NSButtonTypePushOnPushOff];
    self.annotate.accessibilityLabel = @"批注";
    self.annotate.font = [NSFont systemFontOfSize:12];
    self.address = [NSTextField textFieldWithString:@""];
    self.addressWell = [NSView new];
    self.addressWell.wantsLayer = YES;
    self.addressWell.layer.cornerRadius = 7;
    self.addressWell.layer.borderWidth = 1;
    [self.toolbar addSubview:self.addressWell];
    self.addressIcon = [NSImageView imageViewWithImage:[NSImage imageWithSystemSymbolName:@"globe" accessibilityDescription:nil]];
    self.addressIcon.contentTintColor = NSColor.secondaryLabelColor;
    [self.addressWell addSubview:self.addressIcon];
    self.address.font = [NSFont systemFontOfSize:12];
    self.address.bezeled = NO;
    self.address.drawsBackground = NO;
    self.address.placeholderString = @"输入网页地址";
    self.address.accessibilityLabel = @"浏览器地址";
    self.address.target = self;
    self.address.action = @selector(navigate:);
    self.address.cell.sendsActionOnEndEditing = NO;
    self.address.cell.allowsUndo = YES;
    self.address.usesSingleLineMode = YES;
    [self.addressWell addSubview:self.address];
    // Route shortcuts before GPUI handles key equivalents for the workbench.
    __weak WorkBrowser *owner = self;
    __weak NSTextField *address = self.address;
    self.addressKeyMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
        NSEventModifierFlags modifiers = event.modifierFlags & (NSEventModifierFlagCommand |
            NSEventModifierFlagShift | NSEventModifierFlagOption | NSEventModifierFlagControl);
        if ((modifiers & ~NSEventModifierFlagShift) != NSEventModifierFlagCommand ||
            event.window != address.window) return event;
        // GPUI may consume Cmd+V before WebKit receives it. Keep the paste
        // entirely within the focused WebView, including secure text fields.
        NSResponder *target = event.window.firstResponder;
        WKWebView *page = owner.page;
        if (modifiers == NSEventModifierFlagCommand && [event.charactersIgnoringModifiers.lowercaseString isEqualToString:@"v"] &&
            page && !page.hiddenOrHasHiddenAncestor && [target isKindOfClass:NSView.class] &&
            [(NSView *)target isDescendantOf:page] && [target tryToPerform:@selector(paste:) with:nil]) return nil;
        NSText *editor = address.currentEditor;
        if (!editor || editor != event.window.firstResponder) return event;
        NSString *key = event.charactersIgnoringModifiers.lowercaseString;
        if (modifiers & NSEventModifierFlagShift) {
            if (![key isEqualToString:@"z"]) return event;
            [editor.undoManager redo];
        } else if ([key isEqualToString:@"a"]) [editor selectAll:nil];
        else if ([key isEqualToString:@"c"]) [editor copy:nil];
        else if ([key isEqualToString:@"x"]) [editor cut:nil];
        else if ([key isEqualToString:@"v"]) [editor paste:nil];
        else if ([key isEqualToString:@"z"]) [editor.undoManager undo];
        else return event;
        return nil;
    }];
    WKWebViewConfiguration *configuration = [WKWebViewConfiguration new];
    configuration.websiteDataStore = store;
    self.page = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:configuration];
    self.page.navigationDelegate = self;
    [configuration.userContentController addScriptMessageHandler:self contentWorld:annotationWorld() name:@"workAnnotation"];
    self.page.UIDelegate = self;
    self.page.hidden = YES;
    [self addSubview:self.page];
    self.status = [NSTextField wrappingLabelWithString:@"输入地址并按 Enter 打开网页。"];
    self.status.textColor = NSColor.secondaryLabelColor;
    [self addSubview:self.status];
    self.status.font = [NSFont systemFontOfSize:13];
    self.status.alignment = NSTextAlignmentCenter;
    self.divider = [NSView new];
    self.divider.wantsLayer = YES;
    [self.toolbar addSubview:self.divider];
    self.openExternally = [self button:@"arrow.up.right.square" label:@"在默认浏览器中打开" action:@selector(openPageExternally:)];
    NSArray *images = @[[NSImage imageWithSystemSymbolName:@"desktopcomputer" accessibilityDescription:@"自适应"],
                        [NSImage imageWithSystemSymbolName:@"iphone" accessibilityDescription:@"移动视口"]];
    self.viewport = [NSSegmentedControl segmentedControlWithImages:images trackingMode:NSSegmentSwitchTrackingSelectOne target:self action:@selector(changeViewport:)];
    self.viewport.controlSize = NSControlSizeSmall;
    self.viewport.selectedSegment = 0;
    self.viewport.accessibilityLabel = @"网页视口";
    [self.viewport setToolTip:@"自适应" forSegment:0];
    [self.viewport setToolTip:@"移动视口（390 像素）" forSegment:1];
    [self.toolbar addSubview:self.viewport];

    self.more = [[NSPopUpButton alloc] initWithFrame:NSZeroRect pullsDown:YES];
    self.more.bordered = NO;
    self.more.toolTip = @"网页操作";
    self.more.accessibilityLabel = self.more.toolTip;
    self.more.menu.autoenablesItems = NO;
    [(NSPopUpButtonCell *)self.more.cell setArrowPosition:NSPopUpNoArrow];
    [self.more addItemWithTitle:@""];
    self.more.itemArray.firstObject.image = [NSImage imageWithSystemSymbolName:@"ellipsis.circle" accessibilityDescription:nil];
    self.backItem = [self menuItem:@"后退" action:@selector(goBack:)];
    self.forwardItem = [self menuItem:@"前进" action:@selector(goForward:)];
    self.reloadItem = [self menuItem:@"刷新网页" action:@selector(reloadPage:)];
    self.annotationItem = [self menuItem:@"批注" action:@selector(toggleAnnotation:)];
    self.fitItem = [self menuItem:@"自适应" action:@selector(selectViewport:)];
    self.mobileItem = [self menuItem:@"移动视口（390 像素）" action:@selector(selectViewport:)];
    [self.more.menu addItem:NSMenuItem.separatorItem];
    self.externalItem = [self menuItem:@"在默认浏览器中打开" action:@selector(openPageExternally:)];
    [self.toolbar addSubview:self.more];
    [self.page addObserver:self forKeyPath:@"title" options:0 context:NULL];
    [self.page addObserver:self forKeyPath:@"URL" options:0 context:NULL];
    [self updateButtons];
    return self;
}

- (void)notifyPageChanged {
    if (self.selectionCallback) self.selectionCallback(self.selectionContext, 0, NULL);
}

- (void)observeValueForKeyPath:(NSString *)keyPath ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id> *)change context:(void *)context {
    if (object != self.page) {
        [super observeValueForKeyPath:keyPath ofObject:object change:change context:context];
        return;
    }
    if ([keyPath isEqualToString:@"URL"] && !self.page.hidden && !self.address.currentEditor) {
        self.address.stringValue = self.page.URL.absoluteString ?: @"";
    }
    [self notifyPageChanged];
}

- (NSMenuItem *)menuItem:(NSString *)title action:(SEL)action {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:action keyEquivalent:@""];
    item.target = self;
    [self.more.menu addItem:item];
    return item;
}

- (void)layout {
    [super layout];
    CGFloat width = NSWidth(self.bounds), height = NSHeight(self.bounds);
    CGFloat barHeight = MIN(40, height);
    self.toolbar.frame = NSMakeRect(0, 0, width, barHeight);
    self.divider.frame = NSMakeRect(0, 0, width, 1);
    BOOL wide = width >= 570;
    self.back.hidden = width < 230;
    self.forward.hidden = width < 350;
    self.reload.hidden = width < 265;
    self.annotate.hidden = width < 285;
    self.backItem.hidden = !self.back.hidden;
    self.forwardItem.hidden = !self.forward.hidden;
    self.reloadItem.hidden = !self.reload.hidden;
    self.annotationItem.hidden = !self.annotate.hidden;
    self.viewport.hidden = self.openExternally.hidden = !wide;
    self.more.hidden = wide;
    CGFloat left = 6, right = MAX(6, width - 6);
    for (NSButton *control in @[self.back, self.forward, self.reload]) {
        if (!control.hidden) {
            control.frame = NSMakeRect(left, 6, 26, 28);
            left += 27;
        }
    }
    if (wide) {
        right -= 26; self.openExternally.frame = NSMakeRect(right, 6, 26, 28);
        right -= 69; self.viewport.frame = NSMakeRect(right, 7, 65, 26);
    } else {
        right = MAX(0,right-26); self.more.frame = NSMakeRect(right, 6, 26, 28);
    }
    if (!self.annotate.hidden) {
        BOOL titled = width >= 430;
        self.annotate.title = titled ? @"批注" : @"";
        self.annotate.imagePosition = titled ? NSImageLeft : NSImageOnly;
        CGFloat size = titled ? 55 : 27;
        right -= size + 3; self.annotate.frame = NSMakeRect(right, 6, size, 28);
    }
    CGFloat fieldWidth = MAX(0,right-left-8);
    self.addressWell.frame = NSMakeRect(left+3, 6, fieldWidth, 28);
    self.addressIcon.hidden = fieldWidth < 105;
    self.addressIcon.frame = NSMakeRect(8, 7, 14, 14);
    CGFloat inset = self.addressIcon.hidden ? 6 : 27;
    self.address.frame = NSMakeRect(inset, 4, MAX(0,fieldWidth-inset-5), 19);
    CGFloat viewportWidth = self.viewport.selectedSegment == 1 ? MIN(width, 390) : width;
    self.page.frame = NSMakeRect(floor((width - viewportWidth) / 2), barHeight, viewportWidth, MAX(0,height-barHeight));
    self.status.frame = NSMakeRect(14, barHeight + MAX(0,(height-barHeight)/2 - 26), MAX(0,width-28), 52);
}

- (void)updateButtons {
    self.back.enabled = self.canRevealPage || self.page.canGoBack;
    self.forward.enabled = self.page.canGoForward;
    self.reload.enabled = self.retryURL != nil || (!self.page.hidden && self.page.URL != nil);
    self.openExternally.enabled = self.reload.enabled;
    self.annotate.enabled = self.annotatable && !self.page.hidden && self.page.URL != nil;
    self.externalItem.enabled = self.openExternally.enabled;
    self.backItem.enabled = self.back.enabled;
    self.forwardItem.enabled = self.forward.enabled;
    self.reloadItem.enabled = self.reload.enabled;
    self.annotationItem.enabled = self.annotate.enabled;
    self.annotationItem.state = self.annotate.state;
    self.fitItem.state = self.viewport.selectedSegment == 0 ? NSControlStateValueOn : NSControlStateValueOff;
    self.mobileItem.state = self.viewport.selectedSegment == 1 ? NSControlStateValueOn : NSControlStateValueOff;
}

- (void)cancelAnnotation {
    if (!self.annotationToken) return;
    self.annotationToken = nil;
    self.annotate.state = NSControlStateValueOff;
    self.annotate.contentTintColor = nil;
    self.annotate.toolTip = @"批注";
    self.annotationItem.state = NSControlStateValueOff;
    [self.page evaluateJavaScript:@"window.workStopAnnotation?.()" inFrame:nil inContentWorld:annotationWorld() completionHandler:nil];
}

- (void)toggleAnnotation:(id)sender {
    if (self.annotationToken) { [self cancelAnnotation]; return; }
    if (!self.annotate.enabled || self.hidden) return;
    NSNumber *token = @(++self.annotationCounter);
    self.annotationToken = token;
    self.annotate.state = NSControlStateValueOn;
    self.annotationItem.state = NSControlStateValueOn;
    self.annotate.contentTintColor = NSColor.controlAccentColor;
    self.annotate.toolTip = @"选择要批注的页面元素，或再次点击取消";
    [self.window makeFirstResponder:self.page];
    __weak WorkBrowser *owner = self;
    [self.page evaluateJavaScript:annotationScript(token) inFrame:nil inContentWorld:annotationWorld()
       completionHandler:^(id result, NSError *error) {
        (void)result;
        WorkBrowser *browser = owner;
        if (error && [browser.annotationToken isEqual:token]) [browser cancelAnnotation];
    }];
}

- (void)userContentController:(WKUserContentController *)controller didReceiveScriptMessage:(WKScriptMessage *)message {
    if (self.hidden || self.page.hidden || !self.annotatable || !self.annotationToken ||
        message.webView != self.page || !message.frameInfo.isMainFrame || ![message.body isKindOfClass:NSDictionary.class]) return;
    NSDictionary *body = message.body;
    if (![self.annotationToken isEqual:body[@"token"]]) return;
    NSString *tag = body[@"tag"];
    NSString *text = body[@"text"];
    NSURL *page = previewURL(self.page.URL.absoluteString ?: @"");
    [self cancelAnnotation];
    if (!page || ![tag isKindOfClass:NSString.class] || !tag.length || tag.length > 64 ||
        ![text isKindOfClass:NSString.class] || text.length > 80 || !self.selectionCallback) return;
    NSURLComponents *address = [NSURLComponents componentsWithURL:page resolvingAgainstBaseURL:NO];
    address.query = nil;
    address.fragment = nil;
    NSString *url = address.string;
    if (!url.length || url.length > 1024) return;
    NSString *label = [[text componentsSeparatedByCharactersInSet:NSCharacterSet.controlCharacterSet] componentsJoinedByString:@" "];
    NSString *location = [NSString stringWithFormat:@"%@ · <%@>%@", url, tag, label.length ? [@" · " stringByAppendingString:label] : @""];
    const char *utf8 = location.UTF8String;
    if (utf8) self.selectionCallback(self.selectionContext, self.annotationScope, utf8);
}

- (void)goBack:(id)sender {
    if (!self.canRevealPage) {
        self.navigation = [self.page goBack];
        return;
    }
    self.canRevealPage = NO;
    self.retryURL = nil;
    self.address.stringValue = self.page.URL.absoluteString;
    self.status.hidden = YES;
    self.page.hidden = NO;
    [self updateButtons];
}
- (void)goForward:(id)sender { self.navigation = [self.page goForward]; }
- (void)reloadPage:(id)sender {
    if (self.retryURL) {
        self.navigation = [self.page loadRequest:[NSURLRequest requestWithURL:self.retryURL]];
    } else {
        self.navigation = [self.page reload];
    }
}

- (void)selectViewport:(NSMenuItem *)sender {
    self.viewport.selectedSegment = sender == self.mobileItem ? 1 : 0;
    [self changeViewport:nil];
}

- (void)changeViewport:(id)sender {
    [self setNeedsLayout:YES];
    [self layoutSubtreeIfNeeded];
    [self updateButtons];
}

- (void)openPageExternally:(id)sender { [self openCurrentPage]; }

- (BOOL)openCurrentPage {
    NSURL *url = self.retryURL ?: previewURL(self.page.URL.absoluteString ?: @"");
    return url && [NSWorkspace.sharedWorkspace openURL:url];
}

- (void)navigate:(id)sender {
    NSString *text = [self.address.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    NSURL *url = previewURL(text);
    if (!url) {
        self.navigation = nil;
        self.retryURL = self.retryURL ?: previewURL(self.page.URL.absoluteString ?: @"");
        [self cancelAnnotation];
        [self.page stopLoading];
        self.canRevealPage = self.hasLoadedPage && self.page.URL != nil;
        self.page.hidden = YES;
        self.status.hidden = NO;
        self.status.stringValue = self.retryURL
            ? @"请输入不含用户名或密码的完整 HTTP(S) 地址，或点击刷新重新打开上一个地址。"
            : @"请输入不含用户名或密码的完整 HTTP(S) 地址。";
        [self updateButtons];
        return;
    }
    self.navigation = [self.page loadRequest:[NSURLRequest requestWithURL:url]];
}

- (void)webView:(WKWebView *)page decidePolicyForNavigationAction:(WKNavigationAction *)action
 decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    if (previewURL(action.request.URL.absoluteString ?: @"")) decisionHandler(WKNavigationActionPolicyAllow);
    else decisionHandler(WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)page decidePolicyForNavigationResponse:(WKNavigationResponse *)response
 decisionHandler:(void (^)(WKNavigationResponsePolicy))decisionHandler {
    BOOL supported = response.canShowMIMEType && previewURL(response.response.URL.absoluteString ?: @"");
    decisionHandler(supported ? WKNavigationResponsePolicyAllow : WKNavigationResponsePolicyCancel);
}

- (WKWebView *)webView:(WKWebView *)page createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
 forNavigationAction:(WKNavigationAction *)action windowFeatures:(WKWindowFeatures *)features {
    if (!action.targetFrame && action.navigationType == WKNavigationTypeLinkActivated &&
        previewURL(action.request.URL.absoluteString ?: @"")) {
        self.navigation = [page loadRequest:action.request];
    }
    return nil;
}

// WKWebView delegates native <input type=file> selection to its host on macOS.
- (void)webView:(WKWebView *)page runOpenPanelWithParameters:(WKOpenPanelParameters *)parameters
    initiatedByFrame:(WKFrameInfo *)frame completionHandler:(void (^)(NSArray<NSURL *> *))complete {
    NSURL *source = previewURL(frame.request.URL.absoluteString ?: @"");
    if (!source || !self.window || self.hiddenOrHasHiddenAncestor || page.hidden ||
        self.annotationToken || self.window.attachedSheet || parameters.allowsDirectories) {
        complete(nil);
        return;
    }
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = NO;
    panel.canChooseFiles = YES;
    panel.allowsMultipleSelection = parameters.allowsMultipleSelection;
    panel.message = [NSString stringWithFormat:@"选择要提供给 %@ 的文件", source.host];
    WKNavigation *navigation = self.navigation;
    NSWindow *owner = self.window;
    [panel beginSheetModalForWindow:owner completionHandler:^(NSModalResponse result) {
        BOOL current = self.window == owner && self.navigation == navigation &&
            self.page == page && !page.hiddenOrHasHiddenAncestor;
        complete(result == NSModalResponseOK && current ? panel.URLs : nil);
    }];
}

- (void)webView:(WKWebView *)page didStartProvisionalNavigation:(WKNavigation *)navigation {
    [self cancelAnnotation];
    self.retryURL = nil;
    self.canRevealPage = NO;
    self.navigation = navigation;
    self.page.hidden = YES;
    [self updateButtons];
    self.status.hidden = NO;
    self.status.stringValue = @"正在加载网页…";
}

- (void)webView:(WKWebView *)page didCommitNavigation:(WKNavigation *)navigation {
    if (navigation == self.navigation) self.hasLoadedPage = NO;
}

- (void)webView:(WKWebView *)page didFinishNavigation:(WKNavigation *)navigation {
    if (navigation != self.navigation) return;
    self.hasLoadedPage = YES;
    self.address.stringValue = page.URL.absoluteString ?: @"";
    self.status.hidden = YES;
    self.page.hidden = NO;
    [self updateButtons];
}

- (void)webView:(WKWebView *)page didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    [self webView:page didFailNavigation:navigation withError:error];
}

- (void)webView:(WKWebView *)page didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    if (navigation != self.navigation) return;
    NSURL *failedURL = error.userInfo[NSURLErrorFailingURLErrorKey];
    self.retryURL = previewURL(failedURL.absoluteString ?: @"");
    self.canRevealPage = self.hasLoadedPage && page.URL != nil;
    if (self.retryURL) self.address.stringValue = self.retryURL.absoluteString;
    self.page.hidden = YES;
    self.status.hidden = NO;
    self.status.stringValue = error.code == NSURLErrorCancelled ? @"网页导航已取消。" : @"无法加载网页，请检查地址或网络连接。";
    [self updateButtons];
    [self notifyPageChanged];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)page {
    [self cancelAnnotation];
    self.hasLoadedPage = NO;
    self.canRevealPage = NO;
    self.retryURL = self.retryURL ?: previewURL(page.URL.absoluteString ?: @"");
    self.page.hidden = YES;
    self.status.hidden = NO;
    self.status.stringValue = @"网页进程已退出。可刷新后重新加载。";
    [self updateButtons];
}

- (void)restoreFocus {
    NSWindow *window = self.window;
    NSResponder *responder = window.firstResponder;
    if (([responder isKindOfClass:NSView.class] &&
         [(NSView *)responder isDescendantOf:self]) || (responder && responder == self.address.currentEditor)) {
        [window makeFirstResponder:self.superview];
    }
}

- (void)hideAndRestoreFocus {
    if (self.hidden) return;
    [self cancelAnnotation];
    [self restoreFocus];
    self.hidden = YES;
}
@end

bool work_browser_supports_work_profile(void) {
    if (@available(macOS 14.0, *)) return true;
    return false;
}

static NSString *const workStoreUUID = @"8470D145-6BD3-46A3-809D-5B60AA95B603";

static NSUUID *profileIdentifier(const char *storeUUID) {
    if (!storeUUID) return nil;
    NSString *uuid = [NSString stringWithUTF8String:storeUUID];
    if (uuid.length != 36) return nil;
    NSUUID *identifier = [[NSUUID alloc] initWithUUIDString:uuid];
    if (!identifier || [uuid caseInsensitiveCompare:identifier.UUIDString] != NSOrderedSame) return nil;
    uuid_t bytes;
    [identifier getUUIDBytes:bytes];
    return (bytes[6] >> 4) == 4 && (bytes[8] & 0xc0) == 0x80 ? identifier : nil;
}

typedef void (*WorkProfileRemoved)(void *, bool);

static void removeUnusedStore(NSUUID *identifier, void *context, WorkProfileRemoved done, unsigned retries)
    API_AVAILABLE(macos(14.0)) {
    [WKWebsiteDataStore removeDataStoreForIdentifier:identifier completionHandler:^(NSError *error) {
        // WebKit may still be releasing the network process after clearing site data.
        if (error && retries) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                removeUnusedStore(identifier, context, done, retries - 1);
            });
        } else {
            done(context, error == nil);
        }
    }];
}

static WKWebsiteDataStore *profileStore(const char *storeUUID) {
    if (!storeUUID) return WKWebsiteDataStore.defaultDataStore;
    if (@available(macOS 14.0, *)) {
        NSUUID *identifier = profileIdentifier(storeUUID);
        if (!identifier) return nil;
        WKWebsiteDataStore *store = [WKWebsiteDataStore dataStoreForIdentifier:identifier];
        if (store.persistent && [store.identifier isEqual:identifier]) return store;
    }
    return nil;
}

void work_browser_clean_profile(const char *storeUUID, bool deleteProfile, void *context, WorkProfileRemoved done) {
    NSUUID *identifier = profileIdentifier(storeUUID);
    if (!NSThread.isMainThread || (deleteProfile && (!identifier || [identifier.UUIDString isEqualToString:workStoreUUID]))) {
        done(context, false);
        return;
    }
    @autoreleasepool {
        WKWebsiteDataStore *store = profileStore(storeUUID);
        if (!store) {
            done(context, false);
            return;
        }
        // Flush cookies as well as script storage before reusing or removing this store.
        [store removeDataOfTypes:WKWebsiteDataStore.allWebsiteDataTypes modifiedSince:NSDate.distantPast
            completionHandler:^{
                if (!deleteProfile) {
                    done(context, true);
                    return;
                }
                if (@available(macOS 14.0, *)) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                        removeUnusedStore(identifier, context, done, 6);
                    });
                } else {
                    done(context, false);
                }
            }];
    }
}

void *work_browser_create_profile(const void *context, WorkAnnotationSelected callback, const char *consoleScript, const char *store_uuid) {
    WKWebsiteDataStore *store = profileStore(store_uuid);
    if (!store) return NULL;
    WorkBrowser *browser = [[WorkBrowser alloc] initWithDataStore:store];
    WKUserScript *script = [[WKUserScript alloc] initWithSource:[NSString stringWithUTF8String:consoleScript]
        injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES];
    [browser.page.configuration.userContentController addUserScript:script];
    browser.selectionContext = context;
    browser.selectionCallback = callback;
    return (__bridge_retained void *)browser;
}

void work_browser_mount(void *raw, void *parent, double x, double y, double width, double height, bool dark, uint64_t scope, bool annotatable) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    NSView *host = (__bridge NSView *)parent;
    if (browser.superview != host) [host addSubview:browser];
    NSRect bounds = host.bounds;
    NSRect frame = NSMakeRect(NSMinX(bounds) + x, host.flipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height,
                              width, height);
    if (!NSEqualRects(browser.frame, frame)) browser.frame = frame;
    NSAppearanceName appearance = dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua;
    if (![browser.appearance.name isEqualToString:appearance]) {
        browser.appearance = [NSAppearance appearanceNamed:appearance];
        [browser.appearance performAsCurrentDrawingAppearance:^{
            browser.layer.backgroundColor = NSColor.underPageBackgroundColor.CGColor;
            browser.toolbar.layer.backgroundColor = NSColor.windowBackgroundColor.CGColor;
            browser.addressWell.layer.backgroundColor = NSColor.controlBackgroundColor.CGColor;
            browser.addressWell.layer.borderColor = NSColor.separatorColor.CGColor;
            browser.divider.layer.backgroundColor = NSColor.separatorColor.CGColor;
        }];
    }
    if (browser.annotationScope != scope || !annotatable) [browser cancelAnnotation];
    browser.annotationScope = scope;
    browser.annotatable = annotatable;
    browser.hidden = NO;
    [browser updateButtons];
}

void work_browser_navigate(void *raw, const char *url) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    NSString *address = [NSString stringWithUTF8String:url];
    if (!address) return;
    browser.address.stringValue = address;
    [browser navigate:nil];
}

bool work_browser_history(void *raw, bool forward) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (forward && browser.page.canGoForward) { [browser goForward:nil]; return true; }
    if (!forward && browser.back.enabled) { [browser goBack:nil]; return true; }
    return false;
}

bool work_browser_reload(void *raw) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (!browser.reload.enabled) return false;
    [browser reloadPage:nil];
    return true;
}

void work_browser_set_mobile(void *raw, bool mobile) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    browser.viewport.selectedSegment = mobile ? 1 : 0;
    [browser changeViewport:nil];
}

bool work_browser_annotation(void *raw, bool enabled, uint64_t scope) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (!enabled) { [browser cancelAnnotation]; return true; }
    if (browser.hidden || !browser.window || !browser.annotate.enabled || browser.annotationScope != scope) return false;
    if (!browser.annotationToken) [browser toggleAnnotation:nil];
    return browser.annotationToken != nil;
}

bool work_browser_open_external(void *raw) {
    return [(__bridge WorkBrowser *)raw openCurrentPage];
}

size_t work_browser_metadata(void *raw, bool title, uint8_t *buffer, size_t capacity) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    NSString *value = title ? (browser.retryURL ? nil : browser.page.title)
                            : previewURL(browser.page.URL.absoluteString ?: @"").absoluteString;
    if (!value.length) return 0;
    if (title && value.length > 512) value = [value substringToIndex:512];
    NSData *bytes = [value dataUsingEncoding:NSUTF8StringEncoding allowLossyConversion:title];
    if (!bytes.length || bytes.length > capacity) return 0;
    [bytes getBytes:buffer length:bytes.length];
    return bytes.length;
}

bool work_browser_page_size(void *raw, uint32_t *width, uint32_t *height) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (!browser.window || browser.hidden || browser.page.hidden || !browser.hasLoadedPage) return false;
    [browser layoutSubtreeIfNeeded];
    *width = (uint32_t)floor(NSWidth(browser.page.bounds));
    *height = (uint32_t)floor(NSHeight(browser.page.bounds));
    return *width && *height;
}

typedef void (*WorkBrowserCompletion)(void *, bool, const uint8_t *, size_t);

void work_browser_snapshot(void *raw, void *context, WorkBrowserCompletion done) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    WKSnapshotConfiguration *config = [WKSnapshotConfiguration new];
    config.rect = browser.page.bounds;
    config.snapshotWidth = @(NSWidth(config.rect) / MAX(1,browser.window.backingScaleFactor));
    [browser.page takeSnapshotWithConfiguration:config completionHandler:^(NSImage *image, NSError *error) {
        CGImageRef cg = error || !image ? NULL : [image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg) { done(context,false,NULL,0); return; }
        CGImageRetain(cg);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            @autoreleasepool {
                NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
                NSData *data = [rep representationUsingType:NSBitmapImageFileTypeJPEG properties:@{NSImageCompressionFactor: @0.84}];
                CGImageRelease(cg);
                done(context,data.length != 0,data.bytes,data.length);
            }
        });
    }];
}

void work_browser_gesture(void *raw, const char *script, void *context, WorkBrowserCompletion done) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (browser.annotationToken) { done(context,false,NULL,0); return; }
    [browser.page evaluateJavaScript:[NSString stringWithUTF8String:script] inFrame:nil inContentWorld:annotationWorld()
        completionHandler:^(id result, NSError *error) {
            done(context,!error && [result isKindOfClass:NSNumber.class] && [result boolValue],NULL,0);
        }];
}

void work_browser_page_operation(void *raw, const char *script, void *context, WorkBrowserCompletion done) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    if (browser.annotationToken || browser.hidden || browser.page.hidden || !browser.hasLoadedPage) {
        done(context, false, NULL, 0);
        return;
    }
    [browser.page evaluateJavaScript:[NSString stringWithUTF8String:script] inFrame:nil inContentWorld:annotationWorld()
        completionHandler:^(id result, NSError *error) {
            NSData *data = nil;
            if (!error && [result isKindOfClass:NSString.class] && [(NSString *)result length] <= 256 * 1024) {
                data = [result dataUsingEncoding:NSUTF8StringEncoding];
            }
            if (!data.length || data.length > 256 * 1024) { done(context, false, NULL, 0); return; }
            done(context, true, data.bytes, data.length);
        }];
}

// WebKit's public inspectable flag only enables inspection from Safari. Local
// Web Inspector uses private selectors, so check each one before calling it.
@protocol WorkWebInspector <NSObject>
- (void)showConsole;
- (void)show;
@end
@interface WKWebView (WorkInspector)
- (id<WorkWebInspector>)_inspector;
@end
@interface WKPreferences (WorkInspector)
- (void)_setDeveloperExtrasEnabled:(BOOL)enabled;
@end

bool work_browser_open_devtools(void *raw) {
    WKWebView *page = [(__bridge WorkBrowser *)raw page];
    if (!page.window || page.hiddenOrHasHiddenAncestor || !page.URL) return false;
    WKPreferences *preferences = page.configuration.preferences;
    if (![preferences respondsToSelector:@selector(_setDeveloperExtrasEnabled:)] ||
        ![page respondsToSelector:@selector(_inspector)]) return false;
    [preferences _setDeveloperExtrasEnabled:YES];
    id<WorkWebInspector> inspector = [page _inspector];
    if ([inspector respondsToSelector:@selector(showConsole)]) [inspector showConsole];
    else if ([inspector respondsToSelector:@selector(show)]) [inspector show];
    else return false;
    return true;
}

void work_browser_console(void *raw, const char *script, void *context, WorkBrowserCompletion done) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    [browser.page evaluateJavaScript:[NSString stringWithUTF8String:script] completionHandler:^(id result, NSError *error) {
        NSData *data = !error && [result isKindOfClass:NSString.class] ? [result dataUsingEncoding:NSUTF8StringEncoding] : nil;
        if (data.length > 256 * 1024) data = nil;
        done(context, data != nil, data.bytes, data.length);
    }];
}

bool work_browser_focus_page(void *raw) {
    WorkBrowser *browser = (__bridge WorkBrowser *)raw;
    return browser.window && !browser.page.hiddenOrHasHiddenAncestor &&
        [browser.window makeFirstResponder:browser.page];
}

void work_browser_restore_focus(void *raw) {
    [(__bridge WorkBrowser *)raw restoreFocus];
}

void work_browser_hide(void *raw) {
    [(__bridge WorkBrowser *)raw hideAndRestoreFocus];
}

void work_browser_destroy(void *raw) {
    WorkBrowser *browser = (__bridge_transfer WorkBrowser *)raw;
    browser.selectionCallback = NULL;
    [NSEvent removeMonitor:browser.addressKeyMonitor];
    [browser.page removeObserver:browser forKeyPath:@"title"];
    [browser.page removeObserver:browser forKeyPath:@"URL"];
    [browser hideAndRestoreFocus];
    [browser.page.configuration.userContentController removeScriptMessageHandlerForName:@"workAnnotation" contentWorld:annotationWorld()];
    browser.page.navigationDelegate = nil;
    browser.page.UIDelegate = nil;
    [browser.page stopLoading];
    [browser removeFromSuperview];
}
