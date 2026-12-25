import Foundation

typealias Limit = DispatchTime

extension DispatchTime {
    /// The seconds since then.
    var passed: Double { (Double(DispatchTime.now().uptimeNanoseconds) - Double(uptimeNanoseconds)) / 1e9 }
}

/// What the system was asked for, while it does not answer. It may never do so: whoever takes it says until when it waits.
final class Reply<Value> {
    private let lock = NSLock()
    private let arrived = DispatchSemaphore(value: 0)
    private var result: Result<Value, Refusal>?
    private var isAbandoned = false

    /// Asks for it. `read` turns what comes into what is wanted; null if it is something else.
    init(_ ask: (@escaping HandReply) -> Void, read: @escaping (Any?) -> Value?) {
        ask { value, error in
            if let error { return self.give(.failure(Refusal(error as NSError))) }
            guard let value = read(value) else { return self.give(.failure(.failed("the phone gave an odd answer"))) }
            self.give(.success(value))
        }
    }

    /// Does it on the main thread, which has nothing else to do.
    init(onMain body: @escaping () throws -> Value) {
        DispatchQueue.main.async {
            // Whoever asked may have got tired of waiting for what the main thread was stuck in.
            guard !self.lock.withLock({ self.isAbandoned }) else { return }
            do { self.give(.success(try body())) } catch { self.give(.failure(error as? Refusal ?? Refusal(error as NSError))) }
        }
    }

    func take(until limit: Limit) throws -> Value {
        guard arrived.wait(timeout: limit) == .success else {
            lock.withLock { isAbandoned = true }
            throw Refusal.timeout
        }
        guard let result = lock.withLock({ result }) else { throw Refusal.timeout }
        return try result.get()
    }

    /// Only the first one counts.
    private func give(_ value: Result<Value, Refusal>) {
        let isFirst = lock.withLock {
            guard result == nil else { return false }
            result = value
            return true
        }
        if isFirst { arrived.signal() }
    }
}

extension Refusal {
    /// What an error of the system means here. Its words are for whoever looks into it: they do not bring what is on the screen.
    init(_ error: NSError) {
        // The one that tells what happened is often inside others that only say that something did.
        for reason in sequence(first: error, next: { $0.underlyingErrors.first as NSError? }).prefix(8) {
            switch (reason.domain, reason.code) {
            case ("XCTDaemonErrorDomain", 21): self = .handsFull
            case ("FBSOpenApplicationErrorDomain", 4): self = .noApp
            case ("FBSOpenApplicationErrorDomain", 7): self = .locked
            default: continue
            }
            return
        }
        self = .failed("\(error.localizedDescription) (\(error.domain) \(error.code))")
    }
}
