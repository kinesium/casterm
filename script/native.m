// Sends real AppKit events into an app from inside it, for trying what only the system's own key handling does.
// Loaded with DYLD_INSERT_LIBRARIES; listens on $INJECT_SOCKET, a line for a command, a line for its answer.
#import <Cocoa/Cocoa.h>
#import <Carbon/Carbon.h>
#import <objc/message.h>
#import <objc/runtime.h>
#import <sys/socket.h>
#import <sys/un.h>

static TISInputSourceRef forced = NULL;
static TISInputSourceRef currentLayout(void) {
  if (forced) return (TISInputSourceRef)CFRetain(forced);
  return TISCopyCurrentKeyboardLayoutInputSource();
}
__attribute__((used)) static struct { const void *mine; const void *theirs; } interpose[]
  __attribute__((section("__DATA,__interpose"))) = { { (const void *)currentLayout, (const void *)TISCopyCurrentKeyboardLayoutInputSource } };

// The app's windows in the order they opened, and the one that events go to.
static NSArray<NSWindow *> *ownWindows(void) {
  NSPredicate *own = [NSPredicate predicateWithBlock:^BOOL(NSWindow *w, id _) { return [NSStringFromClass(w.class) isEqual:@"GPUIWindow"]; }];
  return [[NSApp.windows filteredArrayUsingPredicate:own] sortedArrayUsingDescriptors:@[[NSSortDescriptor sortDescriptorWithKey:@"windowNumber" ascending:YES]]];
}
static NSWindow __weak *chosen = nil;
static NSWindow *theWindow(void) {
  NSArray<NSWindow *> *own = ownWindows();
  return [own containsObject:chosen] ? chosen : own.firstObject ?: NSApp.windows.firstObject;
}
static BOOL yes(id self, SEL _cmd) { return YES; }
static BOOL isTheWindow(id self, SEL _cmd) { return self == theWindow(); }
static NSWindow *key(id self, SEL _cmd) { return theWindow(); }
static void replace(Class c, SEL s, IMP imp) {
  Method m = class_getInstanceMethod(c, s);
  if (!class_addMethod(c, s, imp, method_getTypeEncoding(m))) method_setImplementation(m, imp);
}
static BOOL terminated = NO, hid = NO;
static void noTerminate(id self, SEL _cmd, id sender) { terminated = YES; }
static void noHide(id self, SEL _cmd, id sender) { hid = YES; }

static void tellKey(NSWindow *w, BOOL isKey) {
  NSNotificationName name = isKey ? NSWindowDidBecomeKeyNotification : NSWindowDidResignKeyNotification;
  NSNotification *told = [NSNotification notificationWithName:name object:w];
  [NSNotificationCenter.defaultCenter postNotification:told];
  SEL tell = isKey ? @selector(windowDidBecomeKey:) : @selector(windowDidResignKey:);
  if ([w.delegate respondsToSelector:tell]) ((void (*)(id, SEL, id))objc_msgSend)(w.delegate, tell, told);
}

// The app counts as active and its window as the one with the keyboard, unseen as they are.
static void watchKeys(void);
static void activate(void) {
  watchKeys();
  replace(NSApplication.class, @selector(isActive), (IMP)yes);
  replace(NSApplication.class, @selector(keyWindow), (IMP)key);
  replace(NSApplication.class, @selector(mainWindow), (IMP)key);
  Class w = theWindow().class;
  replace(w, @selector(isKeyWindow), (IMP)isTheWindow);
  replace(w, @selector(isMainWindow), (IMP)isTheWindow);
  int n = objc_getClassList(NULL, 0); Class *all = (Class *)malloc(sizeof(Class) * n); n = objc_getClassList(all, n);
  for (int i = 0; i < n; i++) if (strstr(class_getName(all[i]), "WryWebView0")) replace(all[i], @selector(acceptsFirstMouse:), (IMP)yes);
  free(all);
  tellKey(theWindow(), YES);
}

static NSString *chars(CGKeyCode code, NSEventModifierFlags flags) {
  TISInputSourceRef source = currentLayout();
  CFDataRef data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
  UInt32 mods = 0, dead = 0; UniChar out[4]; UniCharCount n = 0;
  if (flags & NSEventModifierFlagShift) mods |= shiftKey >> 8;
  if (flags & NSEventModifierFlagOption) mods |= optionKey >> 8;
  if (flags & NSEventModifierFlagControl) mods |= controlKey >> 8;
  if (flags & NSEventModifierFlagCommand) mods |= cmdKey >> 8;
  UCKeyTranslate((const UCKeyboardLayout *)CFDataGetBytePtr(data), code, kUCKeyActionDown, mods, LMGetKbdType(), 0, &dead, 4, &n, out);
  CFRelease(source);
  return [NSString stringWithCharacters:out length:n];
}

// The user's clipboard stays the user's: this process has one of its own.
static NSPasteboard *(*namedBoard)(id, SEL, NSString *);
static NSPasteboard *ownBoard(id self, SEL _cmd) { return namedBoard(NSPasteboard.class, @selector(pasteboardWithName:), @"casterm-native-test"); }
static NSPasteboard *board(id self, SEL _cmd, NSString *name) {
  return namedBoard(self, _cmd, [name isEqual:NSPasteboardNameGeneral] ? @"casterm-native-test" : name);
}
static void ownClipboard(void) {
  Method named = class_getClassMethod(NSPasteboard.class, @selector(pasteboardWithName:));
  namedBoard = (void *)method_setImplementation(named, (IMP)board);
  method_setImplementation(class_getClassMethod(NSPasteboard.class, @selector(generalPasteboard)), (IMP)ownBoard);
}

static void deliver(NSEvent *e) { [NSApp sendEvent:e]; }
// Through the queue, where what watches for events sees it.
static void post(NSEvent *e) { [NSApp postEvent:e atStart:NO]; }

static void press(CGKeyCode code, NSEventModifierFlags flags, int repeats) {
  static NSMutableDictionary *special;
  if (!special) {
    special = [@{ @36: @"\r", @48: @"\t", @49: @" ", @51: @"\x7f", @53: @"\x1b" } mutableCopy];
    int codes[] = { 123, NSLeftArrowFunctionKey, 124, NSRightArrowFunctionKey, 125, NSDownArrowFunctionKey, 126, NSUpArrowFunctionKey, 122, NSF1FunctionKey, 120, NSF2FunctionKey, 99, NSF3FunctionKey, 118, NSF4FunctionKey,
      96, NSF5FunctionKey, 97, NSF6FunctionKey, 98, NSF7FunctionKey, 100, NSF8FunctionKey, 101, NSF9FunctionKey, 109, NSF10FunctionKey, 103, NSF11FunctionKey, 111, NSF12FunctionKey };
    for (int k = 0; k < sizeof codes / sizeof *codes; k += 2) special[@(codes[k])] = [NSString stringWithFormat:@"%C", (unichar)codes[k + 1]];
  }
  NSString *c = special[@(code)], *ignoring = c;
  if (code == 48 && (flags & NSEventModifierFlagShift)) c = ignoring = @"\x19";
  if (!c) { c = chars(code, flags); ignoring = chars(code, flags & NSEventModifierFlagShift); }
  if (code >= 96 && code <= 126) flags |= NSEventModifierFlagFunction;
  NSInteger n = theWindow().windowNumber;
  NSTimeInterval t = NSProcessInfo.processInfo.systemUptime;
  if (flags) post([NSEvent keyEventWithType:NSEventTypeFlagsChanged location:NSZeroPoint modifierFlags:flags timestamp:t windowNumber:n context:nil characters:@"" charactersIgnoringModifiers:@"" isARepeat:NO keyCode:56]);
  for (int i = 0; i <= repeats; i++)
    post([NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:flags timestamp:t windowNumber:n context:nil characters:c charactersIgnoringModifiers:ignoring isARepeat:i > 0 keyCode:code]);
  post([NSEvent keyEventWithType:NSEventTypeKeyUp location:NSZeroPoint modifierFlags:flags timestamp:t windowNumber:n context:nil characters:c charactersIgnoringModifiers:ignoring isARepeat:NO keyCode:code]);
  if (flags) post([NSEvent keyEventWithType:NSEventTypeFlagsChanged location:NSZeroPoint modifierFlags:0 timestamp:t windowNumber:n context:nil characters:@"" charactersIgnoringModifiers:@"" isARepeat:NO keyCode:56]);
}

static void click(CGFloat x, CGFloat y) {
  NSWindow *w = theWindow(); NSPoint p = NSMakePoint(x, w.contentView.frame.size.height - y);
  NSTimeInterval t = NSProcessInfo.processInfo.systemUptime;
  post([NSEvent mouseEventWithType:NSEventTypeMouseMoved location:p modifierFlags:0 timestamp:t windowNumber:w.windowNumber context:nil eventNumber:0 clickCount:0 pressure:0]);
  post([NSEvent mouseEventWithType:NSEventTypeLeftMouseDown location:p modifierFlags:0 timestamp:t windowNumber:w.windowNumber context:nil eventNumber:1 clickCount:1 pressure:1]);
  post([NSEvent mouseEventWithType:NSEventTypeLeftMouseUp location:p modifierFlags:0 timestamp:t windowNumber:w.windowNumber context:nil eventNumber:1 clickCount:1 pressure:0]);
}

static void mouse(NSEventType type, CGFloat x, CGFloat y, int clicks, NSEventModifierFlags flags) {
  NSWindow *w = theWindow();
  post([NSEvent mouseEventWithType:type location:NSMakePoint(x, w.contentView.frame.size.height - y) modifierFlags:flags timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber context:nil eventNumber:1 clickCount:clicks pressure:1]);
}
static NSMutableArray *seen;
static void wheel(CGFloat x, CGFloat y, int pixels, int times) {
  NSWindow *w = theWindow();
  for (int i = 0; i < times; i++) {
    CGEventRef e = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, pixels);
    CGEventSetIntegerValueField(e, kCGScrollWheelEventIsContinuous, 1);
    // An event without a window gives its place on the screen, so that place is the one meant in the window.
    CGEventSetLocation(e, CGPointMake(x, NSScreen.screens[0].frame.size.height - (w.contentView.frame.size.height - y)));
    NSEvent *n = [NSEvent eventWithCGEvent:e];
    // It has no window, so the view is given it.
    NSView *v = [w.contentView.superview hitTest:NSMakePoint(x, w.contentView.frame.size.height - y)];
    [seen addObject:[NSString stringWithFormat:@"%@ %@ at %@ delta %.1f precise %d", v.class, [v respondsToSelector:@selector(scrollWheel:)] ? @"takes" : @"-", NSStringFromPoint(n.locationInWindow), n.scrollingDeltaY, n.hasPreciseScrollingDeltas]];
    [v scrollWheel:n]; CFRelease(e);
  }
}
static void menu(NSMenu *m, int depth, NSMutableString *out) {
  [m update];
  for (NSMenuItem *i in m.itemArray) {
    if (i.separatorItem) { [out appendFormat:@"%*s--|", depth * 2, ""]; continue; }
    NSMutableString *k = [NSMutableString string];
    if (i.keyEquivalentModifierMask & NSEventModifierFlagControl) [k appendString:@"^"];
    if (i.keyEquivalentModifierMask & NSEventModifierFlagOption) [k appendString:@"⌥"];
    if (i.keyEquivalentModifierMask & NSEventModifierFlagShift) [k appendString:@"⇧"];
    if (i.keyEquivalentModifierMask & NSEventModifierFlagCommand) [k appendString:@"⌘"];
    [out appendFormat:@"%*s%@%@  %@%@|", depth * 2, "", i.enabled ? @"" : @"(off) ", i.title, i.keyEquivalent.length ? k : @"", i.keyEquivalent];
    if (i.submenu) menu(i.submenu, depth + 1, out);
  }
}

static BOOL watching = NO; static NSString *picked = nil;
static BOOL (*sendIt)(id, SEL, SEL, id, id);
static BOOL sendAction(id self, SEL _cmd, SEL action, id to, id from) {
  if (watching) { picked = [NSString stringWithFormat:@"%@ (%@)", [from isKindOfClass:NSMenuItem.class] ? [from title] : [from description], NSStringFromSelector(action)]; return YES; }
  return sendIt(self, _cmd, action, to, from);
}

// Who is asked about a key, in their order.
static NSMutableArray *asked;
static BOOL (*windowAsked)(id, SEL, NSEvent *), (*menuAsked)(id, SEL, NSEvent *);
static BOOL windowKey(id self, SEL _cmd, NSEvent *e) { BOOL r = windowAsked(self, _cmd, e); [asked addObject:[NSString stringWithFormat:@"window %d", r]]; return r; }
static BOOL menuKey(id self, SEL _cmd, NSEvent *e) { BOOL top = self == NSApp.mainMenu; BOOL r = menuAsked(self, _cmd, e); if (top) [asked addObject:[NSString stringWithFormat:@"menu %d", r]]; return r; }
static void (*viewDown)(id, SEL, NSEvent *);
static void viewKey(id self, SEL _cmd, NSEvent *e) { [asked addObject:@"GPUIView keyDown"]; viewDown(self, _cmd, e); }

// The path of a key as Apple documents it for an app in front, which this one is not: the key window's views are asked
// about a key equivalent, then the menu bar, and then the window gets the key.
static void (*appSend)(id, SEL, NSEvent *);
static void sendEvent(id self, SEL _cmd, NSEvent *e) {
  if (e.type != NSEventTypeKeyDown && e.type != NSEventTypeKeyUp && e.type != NSEventTypeFlagsChanged) return appSend(self, _cmd, e);
  BOOL equivalent = e.type == NSEventTypeKeyDown && (e.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl | NSEventModifierFlagFunction));
  if (equivalent && ([theWindow() performKeyEquivalent:e] || [NSApp.mainMenu performKeyEquivalent:e])) return;
  [theWindow() sendEvent:e];
}
static void watchKeys(void) {
  if (asked) return; asked = [NSMutableArray array];
  appSend = (void *)method_setImplementation(class_getInstanceMethod(NSApplication.class, @selector(sendEvent:)), (IMP)sendEvent);
  Class w = theWindow().class; Method m = class_getInstanceMethod(w, @selector(performKeyEquivalent:));
  windowAsked = (void *)method_getImplementation(m); class_replaceMethod(w, @selector(performKeyEquivalent:), (IMP)windowKey, method_getTypeEncoding(m));
  menuAsked = (void *)method_setImplementation(class_getInstanceMethod(NSMenu.class, @selector(performKeyEquivalent:)), (IMP)menuKey);
  viewDown = (void *)method_setImplementation(class_getInstanceMethod(NSClassFromString(@"GPUIView"), @selector(keyDown:)), (IMP)viewKey);
}

static NSString *run(NSString *line) {
  NSArray<NSString *> *a = [line componentsSeparatedByString:@" "];
  NSString *c = a[0];
  if ([c isEqual:@"activate"]) { activate(); return @"ok"; }
  if ([c isEqual:@"key"]) { press(a[1].intValue, a.count > 2 ? strtoul(a[2].UTF8String, 0, 0) : 0, a.count > 3 ? a[3].intValue : 0); return @"ok"; }
  if ([c isEqual:@"click"]) { click(a[1].doubleValue, a[2].doubleValue); return @"ok"; }
  if ([c isEqual:@"drag"]) {
    CGFloat x1 = a[1].doubleValue, y1 = a[2].doubleValue, x2 = a[3].doubleValue, y2 = a[4].doubleValue;
    mouse(NSEventTypeMouseMoved, x1, y1, 0, 0); mouse(NSEventTypeLeftMouseDown, x1, y1, 1, 0);
    for (int i = 1; i <= 8; i++) mouse(NSEventTypeLeftMouseDragged, x1 + (x2 - x1) * i / 8, y1 + (y2 - y1) * i / 8, 1, 0);
    mouse(NSEventTypeLeftMouseUp, x2, y2, 1, 0); return @"ok";
  }
  // A drag that stays held: down and a little way, on to wherever it is taken, and up.
  if ([c isEqual:@"hold"]) {
    CGFloat x = a[1].doubleValue, y = a[2].doubleValue;
    mouse(NSEventTypeMouseMoved, x, y, 0, 0); mouse(NSEventTypeLeftMouseDown, x, y, 1, 0); mouse(NSEventTypeLeftMouseDragged, x + 6, y, 1, 0);
    return @"ok";
  }
  if ([c isEqual:@"pull"]) { for (int i = 0; i < 2; i++) mouse(NSEventTypeLeftMouseDragged, a[1].doubleValue + i, a[2].doubleValue, 1, 0); return @"ok"; }
  if ([c isEqual:@"release"]) { mouse(NSEventTypeLeftMouseUp, a[1].doubleValue, a[2].doubleValue, 1, 0); return @"ok"; }
  if ([c isEqual:@"windows"]) {
    NSMutableString *s = [NSMutableString string]; CGFloat height = NSScreen.screens[0].frame.size.height; int n = 1;
    for (NSWindow *w in ownWindows())
      [s appendFormat:@"%d%@ %@ at %.0f %.0f, %.0f x %.0f|", n++, w == theWindow() ? @"*" : @"", w.title, w.frame.origin.x, height - NSMaxY(w.frame), w.frame.size.width, w.frame.size.height];
    return s;
  }
  if ([c isEqual:@"window"]) {
    NSArray<NSWindow *> *own = ownWindows(); NSInteger at = a[1].integerValue - 1;
    if (at < 0 || at >= (NSInteger)own.count) return @"no such window";
    NSWindow *was = theWindow(); chosen = own[at];
    if (was != chosen) { tellKey(was, NO); tellKey(chosen, YES); }
    return @"ok";
  }
  if ([c isEqual:@"clicks"]) { // x y count [flags]
    for (int i = 1; i <= a[3].intValue; i++) { NSEventModifierFlags f = a.count > 4 ? strtoul(a[4].UTF8String, 0, 0) : 0; mouse(NSEventTypeLeftMouseDown, a[1].doubleValue, a[2].doubleValue, i, f); mouse(NSEventTypeLeftMouseUp, a[1].doubleValue, a[2].doubleValue, i, f); }
    return @"ok";
  }
  if ([c isEqual:@"rclick"]) { mouse(NSEventTypeMouseMoved, a[1].doubleValue, a[2].doubleValue, 0, 0); mouse(NSEventTypeRightMouseDown, a[1].doubleValue, a[2].doubleValue, 1, 0); mouse(NSEventTypeRightMouseUp, a[1].doubleValue, a[2].doubleValue, 1, 0); return @"ok"; }
  if ([c isEqual:@"wheel"]) { seen = [NSMutableArray array]; wheel(a[1].doubleValue, a[2].doubleValue, a[3].intValue, a[4].intValue); return seen[0]; }
  if ([c isEqual:@"menu"]) { NSMutableString *s = [NSMutableString string]; menu(NSApp.mainMenu, 0, s); return s; }
  if ([c isEqual:@"pick"]) {
    NSString *title = [line substringFromIndex:5];
    for (NSMenuItem *top in NSApp.mainMenu.itemArray) for (NSMenuItem *i in top.submenu.itemArray)
      if ([i.title isEqual:title]) { [top.submenu update]; if (!i.enabled) return @"off"; [NSApp sendAction:i.action to:i.target from:i]; return @"ok"; }
    return @"no such item";
  }
  if ([c isEqual:@"clipboard"]) return [NSString stringWithFormat:@"[%@]", [ownBoard(nil, 0) stringForType:NSPasteboardTypeString]];
  if ([c isEqual:@"copy"]) { NSPasteboard *b = ownBoard(nil, 0); [b clearContents]; [b setString:[line substringFromIndex:5] forType:NSPasteboardTypeString]; return @"ok"; }
  if ([c isEqual:@"hit"]) {
    NSWindow *w = theWindow(); NSPoint p = NSMakePoint(a[1].doubleValue, w.contentView.frame.size.height - a[2].doubleValue);
    NSView *v = [w.contentView.superview hitTest:p]; NSMutableString *s = [NSMutableString string];
    for (NSView *x = v; x; x = x.superview) [s appendFormat:@"%@ %@|", x.class, NSStringFromRect(x.frame)];
    return s;
  }
  if ([c isEqual:@"equiv"]) {
    // Which item the menu bar takes a key for.
    CGKeyCode code = a[1].intValue; NSEventModifierFlags flags = strtoul(a[2].UTF8String, 0, 0);
    NSEvent *e = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:flags timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:theWindow().windowNumber context:nil characters:chars(code, flags) charactersIgnoringModifiers:chars(code, flags & NSEventModifierFlagShift) isARepeat:NO keyCode:code];
    picked = nil; watching = YES; BOOL took = [NSApp.mainMenu performKeyEquivalent:e]; watching = NO;
    return [NSString stringWithFormat:@"took %d: %@", took, picked];
  }
  if ([c isEqual:@"asked"]) { NSString *r = [asked componentsJoinedByString:@", "]; [asked removeAllObjects]; return r; }
  if ([c isEqual:@"first"]) return [NSString stringWithFormat:@"%@", theWindow().firstResponder.class];
  if ([c isEqual:@"layout"]) {
    // Only this process takes the layout for the current one.
    NSDictionary *want = @{ (__bridge id)kTISPropertyInputSourceID: a[1] };
    NSArray *l = CFBridgingRelease(TISCreateInputSourceList((__bridge CFDictionaryRef)want, true));
    if (!l.count) return @"no such layout";
    forced = (TISInputSourceRef)CFBridgingRetain(l[0]);
    return @"ok";
  }
  if ([c isEqual:@"hold-quit"]) { replace(NSApplication.class, @selector(hideOtherApplications:), (IMP)noHide); replace(NSApplication.class, @selector(unhideAllApplications:), (IMP)noHide); replace(NSApplication.class, @selector(terminate:), (IMP)noTerminate); replace(NSApplication.class, @selector(hide:), (IMP)noHide); return @"ok"; }
  if ([c isEqual:@"quit?"]) return [NSString stringWithFormat:@"terminate %d hide %d", terminated, hid];
  if ([c isEqual:@"terminate"]) { [NSApp terminate:nil]; return @"ok"; }
  return @"?";
}

static void nothing(id self, SEL _cmd) {}
static BOOL (*policy)(id, SEL, NSInteger);
static BOOL prohibited(id self, SEL _cmd, NSInteger wanted) { return policy(self, _cmd, NSApplicationActivationPolicyProhibited); }
__attribute__((constructor)) static void start(void) {
  const char *path = getenv("INJECT_SOCKET"); if (!path || !strstr(getprogname(), "casterm")) return;
  ownClipboard();
  if (getenv("INJECT_HIDDEN")) {
    // A build without the driver would show its window: it stays off the screen, the Dock and the front.
    for (NSString *name in @[@"makeKeyAndOrderFront:", @"orderFront:", @"orderBack:", @"makeMainWindow", @"makeKeyWindow"]) replace(NSWindow.class, NSSelectorFromString(name), (IMP)nothing);
    replace(NSWindow.class, @selector(orderFrontRegardless), (IMP)nothing); replace(NSWindow.class, @selector(orderWindow:relativeTo:), (IMP)nothing);
    for (NSString *name in @[@"activateIgnoringOtherApps:", @"activate"]) replace(NSApplication.class, NSSelectorFromString(name), (IMP)nothing);
    policy = (void *)method_setImplementation(class_getInstanceMethod(NSApplication.class, @selector(setActivationPolicy:)), (IMP)prohibited);
  }
  method_setImplementation(class_getInstanceMethod(NSApplication.class, @selector(hideOtherApplications:)), (IMP)noHide);
  method_setImplementation(class_getInstanceMethod(NSApplication.class, @selector(unhideAllApplications:)), (IMP)noHide);
  Method send = class_getInstanceMethod(NSApplication.class, @selector(sendAction:to:from:));
  sendIt = (void *)method_setImplementation(send, (IMP)sendAction);
  char *mine = strdup(path); unsetenv("INJECT_SOCKET"); unsetenv("DYLD_INSERT_LIBRARIES");
  [NSThread detachNewThreadWithBlock:^{
    int s = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un at = { .sun_family = AF_UNIX }; strlcpy(at.sun_path, mine, sizeof at.sun_path); unlink(mine);
    bind(s, (struct sockaddr *)&at, sizeof at); listen(s, 4);
    while (1) {
      int c = accept(s, 0, 0); if (c < 0) continue;
      FILE *f = fdopen(c, "r+"); char buffer[4096];
      while (fgets(buffer, sizeof buffer, f)) {
        NSString *line = [[NSString stringWithUTF8String:buffer] stringByTrimmingCharactersInSet:NSCharacterSet.newlineCharacterSet];
        __block NSString *answer;
        dispatch_sync(dispatch_get_main_queue(), ^{ @try { answer = run(line); } @catch (NSException *e) { answer = e.description; } });
        fseek(f, 0, SEEK_CUR); fprintf(f, "%s\n", [answer stringByReplacingOccurrencesOfString:@"\n" withString:@" "].UTF8String); fflush(f); fseek(f, 0, SEEK_CUR);
      }
      fclose(f);
    }
  }];
}
