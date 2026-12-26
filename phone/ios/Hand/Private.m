#import "Private.h"
#import <dlfcn.h>
#import <notify.h>
@import XCTest;

// MARK: What is declared nowhere

@interface XCPointerEventPath : NSObject
- (instancetype)initForTouchAtPoint:(CGPoint)point offset:(double)offset;
- (instancetype)initForTextInput;
- (void)moveToPoint:(CGPoint)point atOffset:(double)offset;
- (void)liftUpAtOffset:(double)offset;
- (void)typeText:(NSString *)text atOffset:(double)offset typingSpeed:(NSUInteger)speed shouldRedact:(BOOL)redact;
- (void)typeKey:(NSString *)key modifiers:(NSUInteger)modifiers atOffset:(double)offset;
@end

@interface XCSynthesizedEventRecord : NSObject
- (instancetype)initWithName:(NSString *)name interfaceOrientation:(UIInterfaceOrientation)orientation;
- (void)addPointerEventPath:(XCPointerEventPath *)path;
@end

@interface XCTRunnerDaemonSession : NSObject
+ (instancetype)sharedSession;
- (void)synthesizeEvent:(XCSynthesizedEventRecord *)event completion:(void (^)(BOOL, NSError *))completion;
- (void)fetchAttributes:(NSArray<NSString *> *)names forElement:(id)element reply:(void (^)(NSDictionary *, NSError *))reply;
- (void)fetchSnapshotForElement:(id)element attributes:(NSArray *)attributes parameters:(NSDictionary *)parameters reply:(void (^)(id, NSError *))reply;
- (void)fetchParameterizedAttribute:(NSString *)name forElement:(id)element parameter:(id)parameter reply:(void (^)(id, NSError *))reply;
- (void)getInterfaceOrientationWithReply:(void (^)(NSInteger, NSError *))reply;
- (void)requestApplicationSpecifierForPID:(int)process reply:(void (^)(id, NSError *))reply;
- (void)requestScreenshotWithRequest:(id)request withReply:(void (^)(id, NSError *))reply;
- (void)performDeviceEvent:(id)event completion:(void (^)(BOOL, NSError *))completion;
- (void)launchApplicationWithPath:(NSString *)path bundleID:(NSString *)identifier arguments:(NSArray *)arguments
                      environment:(NSDictionary *)environment completion:(void (^)(BOOL, NSError *))completion;
- (void)openDefaultApplicationForURL:(NSURL *)link completion:(void (^)(BOOL, NSError *))completion;
- (void)requestBackgroundAssertionForPID:(int)process reply:(void (^)(BOOL))reply;
@end

@protocol HandElement
+ (id)elementWithProcessIdentifier:(int)process;
+ (id)deviceElement;
- (int)processIdentifier;
@end

@protocol HandSnapshot
+ (id)axAttributesForElementSnapshotKeyPaths:(NSSet *)paths isMacOS:(BOOL)mac;
+ (NSInteger)elementTypeForAccessibilityElement:(id)element usingAXAttributes_iOS:(NSDictionary *)attributes useLegacyElementType:(BOOL)legacy;
- (id)initWithAccessibilityElement:(id)element;
- (id)accessibilityElement;
- (unsigned long long)traits;
- (unsigned)windowContextID;
@end

@protocol HandAccessibility
- (id)systemApplication;
- (id)hitTestElement:(id)element withPoint:(CGPoint)point error:(NSError **)error;
@end

@protocol HandEncoding
- (id)initWithUniformTypeIdentifier:(NSString *)type compressionQuality:(double)quality;
@end

@protocol HandScreenshot
- (id)initWithScreenID:(long long)screen rect:(CGRect)rect encoding:(id)encoding;
@end

@protocol HandDeviceEvent
+ (id)deviceEventWithPage:(unsigned)page usage:(unsigned)usage duration:(double)duration;
@end

@protocol HandWorkspace
+ (id)defaultWorkspace;
- (NSArray *)allInstalledApplications;
@end

@protocol HandPolicy
+ (id)activePolicy;
- (BOOL)allowsScreenRecordingWithDisallowedReason:(NSString **)why;
- (BOOL)allowsScreenshotWithScreenRecordingActive:(BOOL)active;
@end

@interface XCUIDevice (Hand)
@property (readonly) id<HandAccessibility> accessibilityInterface;
- (void)pressLockButton;
@end

@interface XCUIScreen (Hand)
@property (readonly) long long displayID;
@end

// MARK: Asking without falling

static NSError *problem(NSString *why) {
    return [NSError errorWithDomain:@"Hand" code:1 userInfo:@{NSLocalizedDescriptionKey: why ?: @"unknown"}];
}

/// Does it, and tells an exception as an error.
static void attempt(HandReply reply, void (NS_NOESCAPE ^body)(XCTRunnerDaemonSession *session)) {
    @try {
        XCTRunnerDaemonSession *session = XCTRunnerDaemonSession.sharedSession;
        if (session) body(session);
        else reply(nil, problem(@"there is no session with the system"));
    } @catch (NSException *e) {
        reply(nil, problem(e.reason));
    }
}

/// The same for what is computed with a reply of the system.
static id careful(id (NS_NOESCAPE ^body)(void), NSError **error) {
    @try {
        return body();
    } @catch (NSException *e) {
        if (error) *error = problem(e.reason);
        return nil;
    }
}

// MARK: Nothing is kept

@interface HandKeepsNothing : NSObject
@end

@implementation HandKeepsNothing
/// XCTest looks at these when a test is about to begin, so they have to be there before. They are only for this program: nothing is written on the
/// phone.
+ (void)load {
    [NSUserDefaults.standardUserDefaults registerDefaults:@{@"DisableDiagnosticScreenRecordings": @YES, @"DisableDiagnosticScreenshots": @YES}];
}
@end

NSString *HandKept(void) {
    NSNumber *isAllowed = careful(^id {
        id<HandPolicy> policy = [(id)NSClassFromString(@"_TtC14XCUIAutomation33XCUIDiagnosticScreenCapturePolicy") activePolicy];
        NSString *why = nil;
        return policy ? @([policy allowsScreenRecordingWithDisallowedReason:&why] || [policy allowsScreenshotWithScreenRecordingActive:NO]) : nil;
    }, NULL);
    if (!isAllowed) return @"XCTest does not say whether it keeps it, so this version of Xcode is not one that the hand knows";
    return isAllowed.boolValue ? @"XCTest makes a video of it, or pictures" : nil;
}

@protocol HandOwnApplication
- (void)suspend;
@end

@interface HandLeaves : NSObject
@end

@implementation HandLeaves
/// XCTest does not begin until this program has left the front. If it is not Xcode who has started it (SKYDIVE_ALONE) nobody takes it away, so it
/// goes by itself, also when somebody opens it later.
+ (void)load {
    const char *alone = getenv("SKYDIVE_ALONE");
    if (!alone || !*alone) return;
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(leave) name:UIApplicationDidBecomeActiveNotification object:nil];
    [self leave];
}

/// With something of the system over it, such as the one that asks for the passcode, it is not active: to leave then would be to say no. It will be
/// told again when that has gone.
+ (void)leave {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2), dispatch_get_main_queue(), ^{
        UIApplication *own = UIApplication.sharedApplication;
        if (own.applicationState == UIApplicationStateActive) [(id<HandOwnApplication>)own suspend];
    });
}
@end

/// The one that XCTest gives its notes to.
@interface HandDeaf : NSObject
@end

@implementation HandDeaf
- (void)logDebugMessage:(NSString *)message {
}
@end

NSString *HandNoted(void) {
    HandDeaf *deaf = [HandDeaf new];
    // The part that looks at the screen has a log of its own.
    for (NSString *part in @[@"XC", @"XCTAS"]) {
        void (*set)(id) = dlsym(RTLD_DEFAULT, [part stringByAppendingString:@"SetDebugLogger"].UTF8String);
        id (*get)(void) = dlsym(RTLD_DEFAULT, [part stringByAppendingString:@"DebugLogger"].UTF8String);
        if (!set || !get) return @"XCTest does not say who it tells it to, so this version of Xcode is not one that the hand knows";
        set(deaf);
        if (get() != deaf) return @"XCTest goes on telling it";
    }
    return nil;
}

// MARK: Elements

static NSString *const prefix = @"XC_kAXXCAttribute";

static id attribute(NSDictionary *all, NSString *name) { return all[[prefix stringByAppendingString:name]]; }

/// Texts come as strings, sometimes with attributes, and now and then as numbers.
static NSString *text(id value) {
    if ([value isKindOfClass:NSString.class]) return value;
    if ([value isKindOfClass:NSAttributedString.class]) return [value string];
    if ([value isKindOfClass:NSNumber.class]) return [value stringValue];
    return @"";
}

NSString *HandElementKey(id element) {
    // The process too: two apps can have an element at the same address.
    return careful(^id {
        return [NSString stringWithFormat:@"%d.%@.%@", [element processIdentifier], [element valueForKey:@"elementOrHash"], [element valueForKey:@"elementID"]];
    }, NULL) ?: @"";
}

CGRect HandRectangle(id value) {
    CGRect frame = CGRectZero;
    if ([value isKindOfClass:NSDictionary.class]) CGRectMakeWithDictionaryRepresentation((CFDictionaryRef)value, &frame);
    else if ([value isKindOfClass:NSValue.class] && !strcmp([value objCType], @encode(CGRect))) frame = [value CGRectValue];
    return frame;
}

// MARK: An element

@implementation HandNode

- (instancetype)initWithElement:(id)element type:(NSInteger)type traits:(unsigned long long)traits label:(id)label value:(id)value
                           hint:(id)hint mark:(id)mark view:(id)view frame:(CGRect)frame window:(unsigned)window parent:(NSInteger)parent {
    self = [super init];
    _element = element;
    _key = HandElementKey(element);
    _process = HandProcess(element);
    _type = type;
    _traits = traits;
    _label = [text(label) copy];
    _value = [text(value) copy];
    _hint = [text(hint) copy];
    _mark = [text(mark) copy];
    _view = [text(view) copy];
    _frame = frame;
    _window = window;
    _parent = parent;
    return self;
}

@end

static HandNode *nodeFromAttributes(id element, NSDictionary *all) {
    Class<HandSnapshot> snapshot = NSClassFromString(@"XCElementSnapshot");
    // The type that the tree would give: the bare attribute says 0 for a field of a web page.
    NSInteger type = [snapshot elementTypeForAccessibilityElement:element usingAXAttributes_iOS:all useLegacyElementType:NO];
    return [[HandNode alloc] initWithElement:element type:type traits:[attribute(all, @"Traits") unsignedLongLongValue] label:attribute(all, @"Label")
                                       value:attribute(all, @"Value") hint:attribute(all, @"PlaceholderValue") mark:nil
                                        view:attribute(all, @"ElementType") frame:HandRectangle(attribute(all, @"Frame"))
                                      window:[attribute(all, @"WindowContextId") unsignedIntValue] parent:-1];
}

/// Those of a tree, each one after those that contain it. No screen has so many: it is so that a broken one ends.
static NSArray<HandNode *> *nodesFromSnapshot(id root) {
    static const NSUInteger most = 20000;
    NSMutableArray<HandNode *> *nodes = [NSMutableArray array];
    NSMutableArray *waiting = [NSMutableArray arrayWithObject:@[root, @(-1)]];
    while (waiting.count && nodes.count < most) {
        id<XCUIElementSnapshot> now = waiting.lastObject[0];
        NSInteger parent = [waiting.lastObject[1] integerValue];
        [waiting removeLastObject];
        NSInteger place = nodes.count;
        id element = [(id<HandSnapshot>)now accessibilityElement];
        HandNode *outer = parent < 0 ? nil : nodes[parent];
        // Asked only where another one can begin. A web page does not know which one it is in, and the question is an exception: it is that of what
        // it is in.
        unsigned window = outer.window;
        if (now.elementType == XCUIElementTypeWindow || HandProcess(element) != outer.process) {
            window = [careful(^id { return @([(id<HandSnapshot>)now windowContextID]); }, NULL) unsignedIntValue] ?: window;
        }
        [nodes addObject:[[HandNode alloc] initWithElement:element type:now.elementType traits:[(id<HandSnapshot>)now traits] label:now.label
                                                     value:now.value hint:now.placeholderValue mark:now.identifier view:nil frame:now.frame
                                                    window:window parent:parent]];
        for (id child in now.children.reverseObjectEnumerator) [waiting addObject:@[child, @(place)]];
    }
    return nodes;
}

// MARK: What there is

NSError *HandBegin(void) {
    NSError *error = nil;
    __block NSError *none = nil;
    attempt(^(id value, NSError *e) { none = e; }, ^(XCTRunnerDaemonSession *session) {});
    careful(^id { return XCUIDevice.sharedDevice.accessibilityInterface; }, &error);
    return none ?: error;
}

int HandSystemProcess(void) {
    return [careful(^id { return @([[XCUIDevice.sharedDevice.accessibilityInterface systemApplication] processIdentifier]); }, NULL) intValue];
}

NSNumber *HandIsLocked(void) {
    static int token = NOTIFY_TOKEN_INVALID;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        if (notify_register_check("com.apple.springboard.lockstate", &token) != NOTIFY_STATUS_OK) token = NOTIFY_TOKEN_INVALID;
    });
    uint64_t state = 0;
    return token != NOTIFY_TOKEN_INVALID && notify_get_state(token, &state) == NOTIFY_STATUS_OK ? @(state != 0) : nil;
}

BOOL HandIsOnScreen(NSString *app) {
    return [careful(^id {
        return @([[XCUIApplication alloc] initWithBundleIdentifier:app].state == XCUIApplicationStateRunningForeground);
    }, NULL) boolValue];
}

id HandApplication(int process) {
    return careful(^id { return [(id)NSClassFromString(@"XCAccessibilityElement") elementWithProcessIdentifier:process]; }, NULL);
}

int HandProcess(id element) {
    return [careful(^id { return @([element processIdentifier]); }, NULL) intValue];
}

void HandFetch(id element, NSArray<NSString *> *names, HandReply reply) {
    NSMutableArray *whole = [NSMutableArray array];
    for (NSString *name in names) [whole addObject:[prefix stringByAppendingString:name]];
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session fetchAttributes:whole forElement:element reply:^(NSDictionary *all, NSError *error) {
            NSMutableDictionary *found = [NSMutableDictionary dictionary];
            for (NSString *name in names) found[name] = attribute(all, name);
            reply(error ? nil : found, error);
        }];
    });
}

void HandDescribe(id element, HandReply reply) {
    NSArray *names = @[@"ElementType", @"ElementBaseType", @"AutomationType", @"Traits", @"Label", @"Value", @"PlaceholderValue", @"Frame",
                       @"WindowContextId", @"Parent"];
    NSMutableArray *whole = [NSMutableArray array];
    for (NSString *name in names) [whole addObject:[prefix stringByAppendingString:name]];
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session fetchAttributes:whole forElement:element reply:^(NSDictionary *all, NSError *error) {
            NSError *odd = error;
            id both = error ? nil : careful(^id { return @[nodeFromAttributes(element, all), attribute(all, @"Parent") ?: NSNull.null]; }, &odd);
            reply(both, odd);
        }];
    });
}

void HandTree(id element, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        NSSet *paths = [NSSet setWithArray:@[@"elementType", @"label", @"value", @"placeholderValue", @"identifier", @"frame", @"traits"]];
        id names = [(id)NSClassFromString(@"XCElementSnapshot") axAttributesForElementSnapshotKeyPaths:paths isMacOS:NO];
        if ([names isKindOfClass:NSSet.class]) names = [names allObjects];
        NSNumber *most = @(INT_MAX);
        NSDictionary *whole = @{@"traverseFromParentsToChildren": @1, @"maxArrayCount": most, @"maxDepth": most, @"maxChildren": most};
        [session fetchSnapshotForElement:element attributes:names parameters:whole reply:^(id found, NSError *error) {
            NSError *odd = error;
            NSArray *nodes = error ? nil : careful(^id { return nodesFromSnapshot([found valueForKey:@"rootElementSnapshot"]); }, &odd);
            reply(nodes, odd);
        }];
    });
}

id HandHit(id application, CGPoint point, NSError **error) {
    return careful(^id {
        id root = [(id<HandSnapshot>)[NSClassFromString(@"XCElementSnapshot") alloc] initWithAccessibilityElement:application];
        return [XCUIDevice.sharedDevice.accessibilityInterface hitTestElement:root withPoint:point error:error];
    }, error);
}

void HandPlace(CGPoint point, unsigned window, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        id from = CFBridgingRelease(CGPointCreateDictionaryRepresentation(point));
        id everything = [(id)NSClassFromString(@"XCAccessibilityElement") deviceElement];
        [session fetchParameterizedAttribute:@"XC_kAXXCParameterizedAttributeConvertHostedViewPositionFromContext" forElement:everything
                                   parameter:@[from, @(window), @(XCUIScreen.mainScreen.displayID)] reply:^(id found, NSError *error) {
            CGPoint to = CGPointZero;
            BOOL isPoint = [found isKindOfClass:NSDictionary.class] && CGPointMakeWithDictionaryRepresentation((CFDictionaryRef)found, &to);
            reply(isPoint ? [NSValue valueWithCGPoint:to] : nil, isPoint ? nil : error ?: problem(@"that window has no place"));
        }];
    });
}

void HandTurn(HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session getInterfaceOrientationWithReply:^(NSInteger turn, NSError *error) { reply(error ? nil : @(turn), error); }];
    });
}

void HandIdentifier(int process, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session requestApplicationSpecifierForPID:process reply:^(id found, NSError *error) {
            NSError *odd = error;
            id name = error ? nil : careful(^id { return [found valueForKey:@"bundleIdentifier"]; }, &odd);
            reply(name, odd);
        }];
    });
}

void HandPicture(double quality, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        id encoding = [(id<HandEncoding>)[NSClassFromString(@"XCTImageEncoding") alloc] initWithUniformTypeIdentifier:@"public.jpeg" compressionQuality:quality];
        id request = [(id<HandScreenshot>)[NSClassFromString(@"XCTScreenshotRequest") alloc] initWithScreenID:XCUIScreen.mainScreen.displayID
                                                                                                          rect:CGRectNull encoding:encoding];
        [session requestScreenshotWithRequest:request withReply:^(id picture, NSError *error) {
            NSError *odd = error;
            id bytes = error ? nil : careful(^id { return [picture valueForKey:@"data"]; }, &odd);
            reply(bytes, odd);
        }];
    });
}

// MARK: What is done

static void play(NSArray<XCPointerEventPath *> *paths, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        // The points are always those of the upright phone: turned, iOS takes them for others.
        XCSynthesizedEventRecord *record = [[XCSynthesizedEventRecord alloc] initWithName:@"hand" interfaceOrientation:UIInterfaceOrientationPortrait];
        for (XCPointerEventPath *path in paths) [record addPointerEventPath:path];
        [session synthesizeEvent:record completion:^(BOOL done, NSError *error) { reply(done ? @YES : nil, done ? nil : error ?: problem(@"refused")); }];
    });
}

void HandTouch(NSArray<NSArray<NSNumber *> *> *fingers, HandReply reply) {
    NSError *odd = nil;
    NSArray *paths = careful(^id {
        NSMutableArray *paths = [NSMutableArray array];
        for (NSArray<NSNumber *> *finger in fingers) {
            XCPointerEventPath *path = nil;
            double at = 0;
            for (NSUInteger i = 0; i + 2 < finger.count; i += 3) {
                CGPoint point = CGPointMake(finger[i].doubleValue, finger[i + 1].doubleValue);
                at = finger[i + 2].doubleValue;
                if (path) [path moveToPoint:point atOffset:at];
                else path = [[XCPointerEventPath alloc] initForTouchAtPoint:point offset:at];
            }
            [path liftUpAtOffset:at];
            if (path) [paths addObject:path];
        }
        return paths;
    }, &odd);
    if (paths) play(paths, reply);
    else reply(nil, odd);
}

void HandType(NSString *text, HandReply reply) {
    // The fastest that arrives whole. Redacted: iOS writes the events in its log, and this keeps the text out of it.
    static const NSUInteger lettersPerSecond = 500;
    NSError *odd = nil;
    XCPointerEventPath *path = careful(^id {
        XCPointerEventPath *path = [[XCPointerEventPath alloc] initForTextInput];
        [path typeText:text atOffset:0 typingSpeed:lettersPerSecond shouldRedact:YES];
        return path;
    }, &odd);
    if (path) play(@[path], reply);
    else reply(nil, odd);
}

void HandKey(NSString *key, NSUInteger modifiers, HandReply reply) {
    NSError *odd = nil;
    XCPointerEventPath *path = careful(^id {
        XCPointerEventPath *path = [[XCPointerEventPath alloc] initForTextInput];
        [path typeKey:key modifiers:modifiers atOffset:0];
        return path;
    }, &odd);
    if (path) play(@[path], reply);
    else reply(nil, odd);
}

void HandButton(unsigned page, unsigned usage, double seconds, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        id event = [(id)NSClassFromString(@"XCDeviceEvent") deviceEventWithPage:page usage:usage duration:seconds];
        [session performDeviceEvent:event completion:^(BOOL done, NSError *error) { reply(done ? @YES : nil, done ? nil : error ?: problem(@"refused")); }];
    });
}

void HandOpen(NSString *identifier, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session launchApplicationWithPath:nil bundleID:identifier arguments:@[] environment:@{} completion:^(BOOL done, NSError *error) {
            reply(done ? @YES : nil, done ? nil : error ?: problem(@"refused"));
        }];
    });
}

void HandOpenLink(NSString *link, NSString *identifier, BOOL (^isWanted)(void), HandReply reply) {
    // The app first: it is iOS that says that it is not there, and without it the link would open its page in the browser.
    HandOpen(identifier, ^(id done, NSError *error) {
        if (!done) {
            reply(nil, error);
            return;
        }
        // Whoever asked for it knows by now that it was not done, and the phone can be on something else.
        if (!isWanted()) {
            reply(nil, problem(@"nobody waits for that link any more"));
            return;
        }
        // As when somebody touches it in a page. With `openURL:usingApplication:` the app gets it as an address to open, like the ones that
        // begin with its own name, and that is not how it expects the ones of its web.
        attempt(reply, ^(XCTRunnerDaemonSession *session) {
            [session openDefaultApplicationForURL:[NSURL URLWithString:link] completion:^(BOOL done, NSError *error) {
                reply(done ? @YES : nil, done ? nil : error ?: problem(@"refused"));
            }];
        });
    });
}

void HandKeepAwake(int process, HandReply reply) {
    attempt(reply, ^(XCTRunnerDaemonSession *session) {
        [session requestBackgroundAssertionForPID:process reply:^(BOOL done) { reply(done ? @YES : nil, done ? nil : problem(@"refused")); }];
    });
}

#if TARGET_OS_SIMULATOR

NSError *HandSimulateTurn(NSInteger turn) {
    NSError *odd = nil;
    careful(^id {
        // The same numbers for the phone as for what is on its screen, from 1 to 4.
        XCUIDevice.sharedDevice.orientation = (UIDeviceOrientation)turn;
        return nil;
    }, &odd);
    return odd;
}

NSError *HandSimulateLock(void) {
    NSError *odd = nil;
    careful(^id {
        [XCUIDevice.sharedDevice pressLockButton];
        return nil;
    }, &odd);
    return odd;
}

#endif

// MARK: The apps

static NSDictionary *describeApp(id app) {
    NSString *identifier = text([app valueForKey:@"applicationIdentifier"]);
    if (!identifier.length) return nil;
    NSArray *tags = [app valueForKey:@"appTags"];
    BOOL isClosed = [[app valueForKey:@"launchProhibited"] boolValue] || [[app valueForKey:@"isPlaceholder"] boolValue];
    return @{@"id": identifier, @"name": text([app valueForKey:@"localizedName"]), @"tags": [tags isKindOfClass:NSArray.class] ? tags : @[],
             @"closed": @(isClosed)};
}

NSArray<NSDictionary *> *HandApps(void) {
    return careful(^id {
        NSMutableArray *apps = [NSMutableArray array];
        for (id app in [[(id)NSClassFromString(@"LSApplicationWorkspace") defaultWorkspace] allInstalledApplications]) {
            NSDictionary *one = careful(^id { return describeApp(app); }, NULL);
            if (one) [apps addObject:one];
        }
        return apps;
    }, NULL) ?: @[];
}
