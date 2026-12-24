// What Apple does not document, in one place.
//
// It is called from here and not from Swift for one reason: an exception of Objective-C that goes through Swift ends the program. Here it is
// caught, and what it says comes back as an error like any other. A reply may never come, so whoever asks waits with a limit.

@import UIKit;

NS_ASSUME_NONNULL_BEGIN

typedef void (^HandReply)(id _Nullable value, NSError *_Nullable error);

/// Something on the screen, as the phone tells it.
@interface HandNode : NSObject
/// How the phone finds it again.
@property (readonly) id element;
/// The same for as long as it lives, and of no other element.
@property (readonly) NSString *key;
/// `XCUIElementType`.
@property (readonly) NSInteger type;
/// `UIAccessibilityTraits`, also those that are not public.
@property (readonly) unsigned long long traits;
@property (readonly) NSString *label;
@property (readonly) NSString *value;
/// What a field shows while it is empty.
@property (readonly) NSString *hint;
@property (readonly) CGRect frame;
/// In a tree, the place in it of the one that contains this one, or -1.
@property (readonly) NSInteger parent;
@end

/// Starts the session with the system that takes the pictures and makes the gestures. It waits for it.
NSError *_Nullable HandBegin(void);

/// The process of SpringBoard, or 0.
int HandSystemProcess(void);

/// The element that stands for a whole app.
id _Nullable HandApplication(int process);

/// The process an element belongs to.
int HandProcess(id element);

/// Some attributes of an element, by their short names. An empty dictionary if it has none of them.
void HandFetch(id element, NSArray<NSString *> *names, HandReply reply);

/// An element with what `HandNode` tells of it, and the one that contains it: `@[HandNode, parent or NSNull]`.
void HandDescribe(id element, HandReply reply);

/// Everything in an app: an array of `HandNode`, each one after those that contain it.
void HandTree(id application, HandReply reply);

/// What is on top at a point of the upright screen, in this app. Only on the main thread: from another one it takes a hundred times more.
id _Nullable HandHit(id application, CGPoint point, NSError *_Nullable *_Nullable error);

/// How the screen is turned: a number, as `UIInterfaceOrientation`.
void HandTurn(HandReply reply);

/// The identifier of the app of a process.
void HandIdentifier(int process, HandReply reply);

/// The picture of the screen as JPEG.
void HandPicture(double quality, HandReply reply);

/// Fingers on the upright screen. Each one is a list of `x, y, seconds, x, y, seconds…`.
void HandTouch(NSArray<NSArray<NSNumber *> *> *fingers, HandReply reply);

/// A text as it is, with no corrections.
void HandType(NSString *text, HandReply reply);

/// A key with its modifiers, as `XCUIElement.KeyModifierFlags`.
void HandKey(NSString *key, NSUInteger modifiers, HandReply reply);

/// A button of the phone, by its place in the tables of USB.
void HandButton(unsigned page, unsigned usage, double seconds, HandReply reply);

/// Opens an app, or brings it to the front as it was.
void HandOpen(NSString *identifier, HandReply reply);

/// The apps that are installed: `@{@"id", @"name", @"tags", @"closed"}`. `closed`: iOS does not let it be opened.
NSArray<NSDictionary *> *HandApps(void);

/// Those of one app, or null if it is not there.
NSDictionary *_Nullable HandApp(NSString *identifier);

NS_ASSUME_NONNULL_END
