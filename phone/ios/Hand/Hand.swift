import XCTest

/// The hand starts here. It is a test only because iOS lets nobody else touch the screen of other apps, and it never ends.
final class Hand: XCTestCase {
    private static let usualPort: UInt16 = 47630
    private static let shortestToken = 32

    func testHand() throws {
        continueAfterFailure = true
        // Writing to who has left would end the program.
        signal(SIGPIPE, SIG_IGN)
        if let why = HandKept() { return Hand.leave("what is seen on the screen would stay on the phone: \(why)") }
        let environment = ProcessInfo.processInfo.environment
        guard let token = environment["SKYDIVE_TOKEN"], token.utf8.count >= Hand.shortestToken else {
            return Hand.leave("there is no token of \(Hand.shortestToken) characters or more in SKYDIVE_TOKEN: it does not listen without one")
        }
        // Nothing that this program starts has to know it.
        unsetenv("SKYDIVE_TOKEN")
        guard let port = environment["SKYDIVE_PORT"].map({ UInt16($0) }) ?? Hand.usualPort, port > 0 else {
            return Hand.leave("SKYDIVE_PORT is not a port")
        }
        if let error = HandBegin() { return Hand.leave("iOS does not let it touch the screen: \(error.localizedDescription)") }
        // Not before: if it cannot begin, what Xcode has noted says why.
        if let why = HandNoted() { return Hand.leave("what is typed would stay written on the Mac: \(why)") }

        let routes = Routes(Phone())
        do {
            try Server(port: port, token: token, answer: routes.answer).start()
        } catch {
            return Hand.leave("it cannot listen on the port \(port): \(error.localizedDescription)")
        }
        print("The hand listens on 127.0.0.1:\(port)")
        // Whoever starts it waits for this line before giving the token to what answers in that port.
        fflush(stdout)
        // This thread only looks at what is under a point, when it is asked to: from any other, iOS takes a hundred times longer.
        while true { RunLoop.current.run(until: .distantFuture) }
    }

    private static func leave(_ why: String) {
        print("The hand stops: \(why)")
        exit(1)
    }
}
