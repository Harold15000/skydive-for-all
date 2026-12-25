import Foundation
import os

/// What is asked, already read and with the right token.
struct Request {
    let method: String
    let path: String
    let query: [String: String]
    let body: Data
    /// Whether nobody waits for the answer any more. An order that has not begun by then does not begin.
    let isAbandoned: () -> Bool
}

/// One connection: it reads what is asked and writes what is answered, one after the other.
final class Connection {
    private static let mostHeaders = 16 * 1024
    private static let mostBody = 64 * 1024
    /// For what comes in pieces, and for all that whoever has not shown the token does. One that has shown it can be idle for as long as it wants.
    private static let patience = 10.0

    private let socket: Int32
    private let token: [UInt8]
    private let came = DispatchTime.now()
    private var waiting = Data()
    private let known = OSAllocatedUnfairLock(initialState: false)

    /// Whether it has shown the token.
    var isKnown: Bool { known.withLock { $0 } }

    init(_ socket: Int32, token: [UInt8]) {
        self.socket = socket
        self.token = token
        var yes: Int32 = 1
        let size = socklen_t(MemoryLayout<Int32>.size)
        // Writing to one that has been closed would otherwise end the program.
        setsockopt(socket, SOL_SOCKET, SO_NOSIGPIPE, &yes, size)
        setsockopt(socket, IPPROTO_TCP, TCP_NODELAY, &yes, size)
        setsockopt(socket, SOL_SOCKET, SO_KEEPALIVE, &yes, size)
        // Who asks for a picture and does not read it.
        var limit = timeval(tv_sec: Int(Connection.patience), tv_usec: 0)
        setsockopt(socket, SOL_SOCKET, SO_SNDTIMEO, &limit, socklen_t(MemoryLayout<timeval>.size))
    }

    /// Answers until the other side leaves. It does not close it.
    func serve(_ answer: (Request) -> Answer) {
        while true {
            do {
                guard let request = try next() else { return }
                // What the system gives stays in the thread until it ends, and this one can last for days: each time it is let go.
                guard autoreleasepool(invoking: { write(answer(request).bytes(isLast: false)) }) else { return }
            } catch {
                // What came after is not known to be a request: this connection ends here.
                refuse(error as? Refusal ?? .badRequest("it cannot be read"), patience: 0.5)
                return
            }
        }
    }

    /// The last answer. `patience`: how many seconds it waits for the other side to read it, because if it is closed with something still
    /// to be read, the system throws the answer away.
    func refuse(_ refusal: Refusal, patience: Double) {
        _ = write(Answer(refusal).bytes(isLast: true))
        shutdown(socket, SHUT_WR)
        let limit = DispatchTime.now() + patience
        while fill(until: limit) { waiting.removeAll() }
    }

    /// Whoever is reading or writing in it stops at once.
    func cut() {
        shutdown(socket, SHUT_RDWR)
    }

    func end() {
        close(socket)
    }

    /// Null when the other side has left, or takes too long.
    private func next() throws -> Request? {
        let end = Data("\r\n\r\n".utf8)
        // Without the token there is a single limit, which begins when it comes: to send a letter now and then does not lengthen it.
        let stranger = isKnown ? nil : came + Connection.patience
        if waiting.isEmpty, !fill(until: stranger) { return nil }
        let limit = stranger ?? .now() + Connection.patience
        var head = waiting.range(of: end)
        while head == nil {
            if waiting.count > Connection.mostHeaders { break }
            guard fill(until: limit) else { return nil }
            head = waiting.range(of: end)
        }
        guard let head, waiting.distance(from: waiting.startIndex, to: head.lowerBound) <= Connection.mostHeaders else {
            throw Refusal.badRequest("the headers are too long")
        }
        let lines = String(decoding: waiting[waiting.startIndex..<head.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
        waiting = Data(waiting[head.upperBound...])
        let headers = Headers(lines.dropFirst())

        // Before anything else is read or told.
        guard headers.opens(token) else { throw Refusal.noToken }
        known.withLock { $0 = true }
        guard headers["origin"] == nil else { throw Refusal.fromAPage }

        let first = (lines.first ?? "").components(separatedBy: " ")
        guard first.count == 3, first[2] == "HTTP/1.1" else { throw Refusal.badRequest("it is not HTTP/1.1") }
        guard headers["transfer-encoding"] == nil else { throw Refusal.badRequest("the body has to come with its length") }
        let length = try headers.length()
        guard length <= Connection.mostBody else { throw Refusal.badRequest("the body is too long") }
        if length > waiting.count, headers["expect"] != nil { _ = write(Data("HTTP/1.1 100 Continue\r\n\r\n".utf8)) }
        while waiting.count < length { guard fill(until: limit) else { return nil } }
        let body = Data(waiting.prefix(length))
        waiting = Data(waiting.dropFirst(length))

        guard let target = Target(first[1]) else { throw Refusal.badRequest("the address cannot be read") }
        return Request(method: first[0], path: target.path, query: target.query, body: body, isAbandoned: { [socket] in Connection.isClosed(socket) })
    }

    /// Reads what there is, and waits for it. False when there will be nothing else.
    private func fill(until limit: DispatchTime?) -> Bool {
        var piece = [UInt8](repeating: 0, count: 16 * 1024)
        while true {
            var ready = pollfd(fd: socket, events: Int16(POLLIN), revents: 0)
            var left: Int32 = -1
            if let limit {
                let now = DispatchTime.now().uptimeNanoseconds
                guard limit.uptimeNanoseconds > now else { return false }
                left = Int32((limit.uptimeNanoseconds - now) / 1_000_000) + 1
            }
            let found = poll(&ready, 1, left)
            if found < 0, errno == EINTR { continue }
            guard found > 0 else { return false }
            let count = read(socket, &piece, piece.count)
            if count < 0, errno == EINTR { continue }
            guard count > 0 else { return false }
            waiting.append(contentsOf: piece.prefix(count))
            return true
        }
    }

    private func write(_ data: Data) -> Bool {
        data.withUnsafeBytes { bytes in
            guard let start = bytes.baseAddress else { return true }
            var sent = 0
            while sent < bytes.count {
                let count = Darwin.write(socket, start + sent, bytes.count - sent)
                if count < 0, errno == EINTR { continue }
                guard count > 0 else { return false }
                sent += count
            }
            return true
        }
    }

    private static func isClosed(_ socket: Int32) -> Bool {
        var byte: UInt8 = 0
        let count = recv(socket, &byte, 1, MSG_PEEK | MSG_DONTWAIT)
        return count == 0 || (count < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)
    }
}

/// The headers of a request.
private struct Headers {
    private var values: [String: [String]] = [:]

    init(_ lines: ArraySlice<String>) {
        for line in lines {
            guard let colon = line.firstIndex(of: ":") else { continue }
            values[line[..<colon].lowercased(), default: []].append(line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces))
        }
    }

    subscript(name: String) -> String? { values[name]?.first }

    /// Whether they bring this token. It takes the same time wherever they differ.
    func opens(_ token: [UInt8]) -> Bool {
        guard let given = values["authorization"], given.count == 1, given[0].lowercased().hasPrefix("bearer ") else { return false }
        let other = Array(given[0].dropFirst("bearer ".count).utf8)
        return other.count == token.count && timingsafe_bcmp(other, token, token.count) == 0
    }

    func length() throws -> Int {
        guard let all = values["content-length"] else { return 0 }
        guard all.count == 1, let length = Int(all[0]), length >= 0, all[0].allSatisfy(\.isASCIIDigit) else {
            throw Refusal.badRequest("the length of the body cannot be read")
        }
        return length
    }
}

private extension Character {
    var isASCIIDigit: Bool { ("0"..."9").contains(self) }
}

/// The path and what comes after `?`.
private struct Target {
    let path: String
    var query: [String: String] = [:]

    init?(_ text: String) {
        let parts = text.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        guard let first = parts.first, first.hasPrefix("/") else { return nil }
        path = String(first)
        guard parts.count > 1 else { return }
        for pair in parts[1].split(separator: "&") {
            let sides = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            guard let name = sides.first?.removingPercentEncoding, let value = (sides.count > 1 ? sides[1] : "").removingPercentEncoding else { return nil }
            query[name] = value
        }
    }
}
