import Foundation

typealias Limit = DispatchTime

/// What the system was asked for, while it does not answer. It may never do so: whoever takes it says until when it waits.
final class Reply<Value> {
    private let lock = NSLock()
    private let arrived = DispatchSemaphore(value: 0)
    private var result: Result<Value, Refusal>?
    private var isAbandoned = false

    /// Asks for it. `read` turns what comes into what is wanted; null if it is something else.
    init(_ ask: (@escaping HandReply) -> Void, read: @escaping (Any?) -> Value?) {
        ask { value, error in
            if let error { return self.give(.failure(Reply.refusal(for: error as NSError))) }
            guard let value = read(value) else { return self.give(.failure(.failed("the phone gave an odd answer"))) }
            self.give(.success(value))
        }
    }

    /// Does it on the main thread, which has nothing else to do.
    init(onMain body: @escaping () throws -> Value) {
        DispatchQueue.main.async {
            // Whoever asked may have got tired of waiting for what the main thread was stuck in.
            guard !self.lock.withLock({ self.isAbandoned }) else { return }
            do { self.give(.success(try body())) } catch { self.give(.failure(error as? Refusal ?? Reply.refusal(for: error as NSError))) }
        }
    }

    func take(until limit: Limit) throws -> Value {
        guard arrived.wait(timeout: limit) == .success else {
            lock.withLock { isAbandoned = true }
            throw Refusal.timeout
        }
        // For whoever takes it again.
        arrived.signal()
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

    /// The words of the system, which are for whoever looks into it: they never bring what is on the screen.
    private static func refusal(for error: NSError) -> Refusal {
        if error.domain == "XCTDaemonErrorDomain", error.code == 21 { return .handsFull }
        return .failed("\(error.localizedDescription) (\(error.domain) \(error.code))")
    }
}
