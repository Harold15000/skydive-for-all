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
/// The one it belongs to: what is on the screen of an app can be drawn by several.
@property (readonly) int process;
/// `XCUIElementType`.
@property (readonly) NSInteger type;
/// `UIAccessibilityTraits`, also those that are not public.
@property (readonly) unsigned long long traits;
@property (readonly) NSString *label;
@property (readonly) NSString *value;
/// What a field shows while it is empty.
@property (readonly) NSString *hint;
/// What whoever made the app calls it, the same in every language. Only in a tree, and often empty.
@property (readonly) NSString *mark;
/// The class of the view. Only out of a tree.
@property (readonly) NSString *view;
/// In the points of its window. Those of the app in front are the ones of the screen as it is seen.
@property (readonly) CGRect frame;
/// The number of its window, or 0 if it is not known. What is in a web page does not say it: in a tree, it has that of what it is in.
@property (readonly) unsigned window;
/// In a tree, the place in it of the one that contains this one, or -1.
@property (readonly) NSInteger parent;
@end

/// Why the screen would be kept somewhere, or null if it will not be. While a test lasts, XCTest makes by itself a video of all that is seen, and
/// this one never ends. This program forbids it as soon as it is loaded, and here it asks XCTest whether it has heard.
NSString *_Nullable HandKept(void);

/// Why Xcode would go on taking notes, or null if it will not. XCTest tells it all that it does, for whoever looks for a failure, and it stays on the
/// Mac: every key that is pressed and the title of every page among it. From here on it tells it nothing.
NSString *_Nullable HandNoted(void);

/// Starts the session with the system that takes the pictures and makes the gestures. It waits for it.
NSError *_Nullable HandBegin(void);

/// The process of SpringBoard, or 0.
int HandSystemProcess(void);

/// Whether the lock screen is there, or null if iOS does not say. It tells it a second and a half after the button is pressed.
NSNumber *_Nullable HandIsLocked(void);

/// Whether an app is on the screen, also if something of the system is over it. On the main thread. From the first time that it is asked for one,
/// XCTest follows it, and the answer is at hand.
BOOL HandIsOnScreen(NSString *app);

/// The element that stands for a whole app.
id _Nullable HandApplication(int process);

/// The process an element belongs to.
int HandProcess(id element);

/// The `key` of its `HandNode`, without asking the phone for anything.
NSString *HandElementKey(id element);

/// What the attributes `Frame` bring. An empty one if it is something else.
CGRect HandRectangle(id _Nullable value);

/// Some attributes of an element, by their short names. An empty dictionary if it has none of them.
void HandFetch(id element, NSArray<NSString *> *names, HandReply reply);

/// An element with what `HandNode` tells of it, and the one that contains it: `@[HandNode, parent or NSNull]`.
void HandDescribe(id element, HandReply reply);

/// Everything in an element, which can be a whole app: an array of `HandNode` that begins with it, each one after those that contain it.
void HandTree(id element, HandReply reply);

/// What is on top at a point of the upright screen, in this app. Only on the main thread: from another one it takes a hundred times more.
id _Nullable HandHit(id application, CGPoint point, NSError *_Nullable *_Nullable error);

/// Where on the upright screen is a point of a window: a `CGPoint` in an `NSValue`. The windows that other processes draw inside an app, such as
/// the sheet to share, can be anywhere.
void HandPlace(CGPoint point, unsigned window, HandReply reply);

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

/// Opens that app, and then this link of the web as if somebody had touched it: iOS gives it to the app if its web says that it is for it, and
/// otherwise to the browser. The app decides what it does with it. `isWanted`: whether somebody still waits for it, once the app is there. If
/// nobody does, the link is not opened.
void HandOpenLink(NSString *link, NSString *identifier, BOOL (^isWanted)(void), HandReply reply);

/// Asks iOS not to stop the app of this process while it is not in front, for as long as this program runs. An error if it does not want to.
void HandKeepAwake(int process, HandReply reply);

/// The apps that iOS tells of: `@{@"id", @"name", @"tags", @"closed"}`. `closed`: it does not let it be opened. On a real iPhone it tells of
/// few or none, since this program has no permission of Apple to know.
NSArray<NSDictionary *> *HandApps(void);

#if TARGET_OS_SIMULATOR
/// What a person does to the phone with their hands, for the checks. On the main thread.
NSError *_Nullable HandSimulateTurn(NSInteger turn);
NSError *_Nullable HandSimulateLock(void);
#endif

NS_ASSUME_NONNULL_END
